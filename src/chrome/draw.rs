//! Turn a strip layout into rects and glyphs (physical px).

use std::time::{Duration, Instant};

use crate::agent::status::{Mark, PaneStatus};
use crate::procinfo::TabTitle;
use crate::render::cells::{Frame, GlyphInstance, RectInstance, RectShape};
use crate::render::glyphs::GlyphCache;
use crate::render::icons::{Icon, SPINNER_SIZE};
use crate::render::ui_text::{Face, UiRun, layout_text, layout_ui_text, line_height};
use crate::theme::Rgba;

use super::needs_you::{DropdownLayout, EMPTY_TEXT, ListItem, ListMetrics, NeedsYouMenu, TAKE_BACK, format_waited, granted_words};
use super::confirm::{CardLayout, CardMetrics, ConfirmCard, button_label, cancel_label, card_text};
use super::strip::{Rect, StripHit, StripLayout, StripMetrics, WindowButton};

/// Dark-theme chrome colours, from the mockup.
pub mod palette {
    use crate::theme::Rgba;
    pub fn strip() -> Rgba { Rgba::from_hex(0x0f1012) }
    /// A team's own colour, by the number it was given: its line and pill.
    pub fn team(hue: u8) -> Rgba {
        // None of them a status colour.
        const HUES: [u32; 4] = [0xc792ea, 0x5ccfe6, 0xf78fb3, 0xd0c4a0];
        Rgba::from_hex(HUES[usize::from(hue) % HUES.len()])
    }
    pub fn active_tab() -> Rgba { Rgba::from_hex(0x1a1b1f) }
    pub fn context_bar() -> Rgba { Rgba::from_hex(0x4a5570) }
    pub fn hover_tab() -> Rgba { Rgba::from_hex(0x16171a) }
    pub fn hover_button() -> Rgba { Rgba::from_hex(0x2a2d33) }
    pub fn active_title() -> Rgba { Rgba::from_hex(0xecedf0) }
    pub fn active_folder() -> Rgba { Rgba::from_hex(0xa2a7b1) }
    /// Tabs you are not in sit well back from the one you are.
    pub fn title() -> Rgba { Rgba::from_hex(0x9da1a9) }
    pub fn folder() -> Rgba { Rgba::from_hex(0x878c96) }
    pub fn active_control() -> Rgba { Rgba::from_hex(0x9a9ea6) }
    pub fn control() -> Rgba { Rgba::from_hex(0x7d818a) }
    pub fn pill_edge() -> Rgba { Rgba::from_hex(0x3d4048) }
    pub fn separator() -> Rgba { Rgba::from_hex(0x2a2c31) }
    pub fn prompt_icon() -> Rgba { Rgba::from_hex(0x7d818a) }
    pub fn card() -> Rgba { Rgba::from_hex(0x202227) }
    /// An agent's card in the needs-you list, the selected one, and the
    /// box in a card that says what a permission is for.
    pub fn row() -> Rgba { Rgba::from_hex(0x272a30) }
    pub fn row_selected() -> Rgba { Rgba::from_hex(0x31353d) }
    pub fn inset() -> Rgba { Rgba::from_hex(0x1a1c20) }
    pub fn card_body() -> Rgba { Rgba::from_hex(0xc4c7cd) }
    pub fn cancel_button() -> Rgba { Rgba::from_hex(0x2a2d33) }
    pub fn close_button() -> Rgba { Rgba::from_hex(0x82aaff) }
    /// Behind text the find bar matched, and behind the match stepped to.
    pub fn found() -> Rgba { Rgba::from_hex(0x4d4320) }
    pub fn found_current() -> Rgba { Rgba::from_hex(0x8f6a14) }
    pub fn close_button_text() -> Rgba { Rgba::from_hex(0x0f1012) }
    /// Lighter than a selected row, which it sits on.
    pub fn deny_button() -> Rgba { Rgba::from_hex(0x3d414a) }
    pub fn window_button() -> Rgba { Rgba::from_hex(0x202227) }
    pub fn working() -> Rgba { Rgba::from_hex(0x82aaff) }
    pub fn waiting() -> Rgba { Rgba::from_hex(0xf0b46a) }
    pub fn done() -> Rgba { Rgba::from_hex(0x96b6c7) }
    pub fn failed() -> Rgba { Rgba::from_hex(0xf07178) }
    pub fn dim() -> Rgba { Rgba::from_hex(0x8b8f98) }
}

/// Working tabs keep their agent glyph inside a rotating ring.
/// Marked tabs keep their glyph beside a status badge when available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabIcon {
    Prompt,
    Agent(Icon),
    Working { glyph: Option<Icon>, frame: u8 },
    Marked { glyph: Option<Icon>, mark: Mark, glow: u8 },
}

/// Ridge's own glyph for a known agent; a plain ring for others.
pub fn agent_glyph(agent: &str) -> Icon {
    match agent {
        "claude" => Icon::Claude,
        "codex" => Icon::Codex,
        "opencode" => Icon::Opencode,
        "gemini" => Icon::Gemini,
        _ => Icon::Ring,
    }
}

/// The icon for a pane with `status` running `agent`; `frame` is the
/// spinner's current frame.
pub fn tab_icon(status: crate::agent::status::Status, mark: Mark, agent: Option<&str>, frame: u8) -> TabIcon {
    use crate::agent::status::Status;
    match status {
        Status::Shell => TabIcon::Prompt,
        Status::Working => TabIcon::Working { glyph: agent.map(agent_glyph), frame },
        Status::Waiting => TabIcon::Marked { glyph: agent.map(agent_glyph), mark, glow: GLOW_STEPS },
        Status::Idle => TabIcon::Agent(agent.map_or(Icon::Ring, agent_glyph)),
    }
}

const DONE_GLOW: Duration = Duration::from_secs(3);
const GLOW_STEPS: u8 = 10;
const FADE_STEP: Duration = Duration::from_millis(30);

/// The icon and its next change. Only the last 300 ms of the green
/// glow need frames. Anchor each step to completion so delays never add up.
pub(crate) fn pane_icon(pane: &PaneStatus, now: Instant, frame: u8) -> (TabIcon, Option<Instant>) {
    let mut icon = tab_icon(pane.status(now), pane.mark(), pane.agent(), frame);
    if let (TabIcon::Marked { glow, .. }, Some(at)) = (&mut icon, pane.finished_at()) {
        let end = at + DONE_GLOW;
        let left = end.saturating_duration_since(now);
        *glow = left.as_nanos().div_ceil(FADE_STEP.as_nanos()).min(u128::from(GLOW_STEPS)) as u8;
        if *glow > 0 {
            let next = end - FADE_STEP * u32::from(*glow - 1);
            return (icon, Some(next));
        }
    }
    (icon, None)
}

fn mark_colour(mark: Mark) -> Rgba {
    match mark {
        Mark::Done => palette::done(),
        Mark::Failed => palette::failed(),
        Mark::Asking => palette::waiting(),
    }
}

/// The full-size status dot's diameter, logical px.
pub const WAITING_DOT: f32 = 8.0;

/// The line under a team's band.
const TEAM_LINE: f32 = 2.0;
/// The context bar along a tab's bottom edge.
pub const CONTEXT_BAR_H: f32 = 2.0;
pub const CONTEXT_BAR_INSET: f32 = 12.0;

pub struct StripView<'a> {
    pub titles: &'a [TabTitle],
    pub active: usize,
    pub hovered: Option<StripHit>,
    /// (tab index, pointer x in logical px) while a tab is being dragged.
    pub dragging: Option<(usize, f32)>,
    /// One per tab, in the same order as `titles`.
    pub icons: &'a [TabIcon],
    /// Codex was detected, but this pane has no live Ridge relay.
    pub standalone: &'a [bool],
    pub awake: AwakeIcon,
    /// On macOS the compositor draws the rings over the static glyphs.
    pub native_spinners: bool,
    /// Keep the inbox selected while the panel is open.
    pub needs_you_open: bool,
    /// Per tab (as `titles`; may be shorter): how full its agent's
    /// context window is, when the agent says.
    pub context: &'a [Option<u8>],
    /// Per tab (as `titles`; may be shorter): its place in a team.
    pub teams: &'a [crate::chrome::strip::TeamMark],
}

/// The keep-awake button's look: off, holding the machine awake because
/// agents are working, or pinned on by the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AwakeIcon {
    #[default]
    Off,
    Holding,
    Pinned,
}

/// Append the strip to `frame`: background, tabs (the active one with
/// rounded top and flares, in the terminal colour so it joins the terminal),
/// separators, `+` and window buttons. Returns the icon slots (logical px)
/// of working tabs whose spinner the system draws.
pub fn draw_strip(view: &StripView, layout: &StripLayout, scale: f32, cache: &mut GlyphCache, frame: &mut Frame) -> Vec<Rect> {
    let mut lifted = Frame::default();
    let slots = draw_strip_layers(view, layout, scale, cache, &mut TitleWidths::default(), frame, &mut lifted);
    frame.rects.append(&mut lifted.rects);
    frame.glyphs.append(&mut lifted.glyphs);
    slots
}

/// [`draw_strip`], with a tab being dragged drawn into `lifted` instead:
/// a layer to render after the strip's, so the tab covers what it passes.
pub fn draw_strip_layers(
    view: &StripView,
    layout: &StripLayout,
    scale: f32,
    cache: &mut GlyphCache,
    widths: &mut TitleWidths,
    frame: &mut Frame,
    lifted: &mut Frame,
) -> Vec<Rect> {
    type M = StripMetrics;
    let s = scale;
    let r = |rect: Rect, colour: Rgba, shape: RectShape, radius: f32| {
        RectInstance::shaped(rect.x * s, rect.y * s, rect.w * s, rect.h * s, colour, shape, radius * s)
    };
    frame.rects.push(r(layout.drag_area, palette::strip(), RectShape::Plain, 0.0));
    let mut spinner_slots = Vec::new();

    let hovered_tab = match view.hovered {
        Some(StripHit::Tab(i) | StripHit::Close(i)) => Some(i),
        _ => None,
    };
    // A dragged tab is drawn last, at the pointer (its left edge at x,
    // kept inside the strip).
    let dragged = view.dragging.filter(|&(i, _)| i < layout.tabs.len());
    // A team's tabs share a band, underlined in the colour of what the
    // team most needs.
    use crate::chrome::strip::{Dot, TeamMark};
    let dot_colour = |dot: Dot| match dot {
        Dot::Idle => palette::dim(),
        Dot::Working => palette::working(),
        Dot::Waiting => palette::waiting(),
        Dot::Done => palette::done(),
        Dot::Failed => palette::failed(),
    };
    // A team is a group in its own colour: one line under all its tabs,
    // drawn over them once they are down.
    let mut team_lines = Vec::new();
    for (k, mark) in view.teams.iter().enumerate() {
        let (TeamMark::Lead { hue, .. }, Some(lead)) = (mark, layout.tabs.get(k)) else { continue };
        let mut right = lead.rect.right();
        for (j, slot) in layout.tabs.iter().enumerate().skip(k + 1) {
            if view.teams.get(j) != Some(&TeamMark::Member) {
                break;
            }
            if slot.rect.w > 0.0 {
                right = right.max(slot.rect.right());
            }
        }
        // From its chip, in front of the lead, to its last tab.
        let left = crate::chrome::strip::chip_rect(lead, mark).map_or(lead.rect.x, |chip| chip.x);
        let line = Rect { x: left, y: lead.rect.y + lead.rect.h - TEAM_LINE, w: right - left, h: TEAM_LINE };
        // The tab you are in opens onto its terminal: the line stops
        // either side of it, clear of its flared corners.
        let gap = layout.tabs.get(view.active).map(|t| t.rect).filter(|t| t.w > 0.0 && t.x >= left && t.right() <= right);
        match gap {
            Some(tab) => {
                let (a, b) = (tab.x - M::RADIUS, tab.right() + M::RADIUS);
                for (x, end) in [(left, a), (b, right)] {
                    if end > x {
                        team_lines.push((Rect { x, w: end - x, ..line }, palette::team(*hue)));
                    }
                }
            },
            None => team_lines.push((line, palette::team(*hue))),
        }
    }
    // What each title shows: tabs you are not in, what tells them apart.
    let mut labels = tab_labels(view, layout, s, cache, widths);
    let order = (0..layout.tabs.len()).filter(|&i| dragged.is_none_or(|(d, _)| d != i)).chain(dragged.map(|(d, _)| d));
    for i in order {
        if layout.tabs[i].rect.w == 0.0 {
            // Folded away into its lead.
            continue;
        }
        let mut slot = layout.tabs[i].clone();
        if let Some((_, x)) = dragged.filter(|&(d, _)| d == i) {
            let max_x = (layout.drag_area.w - slot.rect.w).max(0.0);
            slot = slot.shifted(x.clamp(0.0, max_x) - slot.rect.x);
        }
        let slot = &slot;
        // The dragged tab goes on the layer above.
        let frame: &mut Frame = if dragged.is_some_and(|(d, _)| d == i) { &mut *lifted } else { &mut *frame };
        let active = i == view.active;
        let tab = slot.rect;
        if active {
            // Reach RADIUS below the strip so the tab runs into the terminal.
            let body = Rect { h: tab.h + M::RADIUS, ..tab };
            frame.rects.push(r(body, palette::active_tab(), RectShape::RoundedTop, M::RADIUS));
            let flare_y = M::HEIGHT - M::RADIUS;
            let left = Rect { x: tab.x - M::RADIUS, y: flare_y, w: M::RADIUS, h: M::RADIUS };
            let right = Rect { x: tab.right(), y: flare_y, w: M::RADIUS, h: M::RADIUS };
            frame.rects.push(r(left, palette::active_tab(), RectShape::FlareLeft, M::RADIUS));
            frame.rects.push(r(right, palette::active_tab(), RectShape::FlareRight, M::RADIUS));
        } else if hovered_tab == Some(i) || dragged.is_some_and(|(d, _)| d == i) {
            frame.rects.push(r(tab, palette::hover_tab(), RectShape::RoundedTop, M::RADIUS));
        }
        let state = view.icons.get(i).copied().unwrap_or(TabIcon::Prompt);
        if let TabIcon::Marked { mark, glow: level, .. } = state && level > 0 {
            // Keep the selected tab's base and the context bar clear.
            let mut glow = mark_colour(mark);
            glow.0[3] = if mark == Mark::Done { 0.23 * f32::from(level) / f32::from(GLOW_STEPS) } else { 0.35 };
            frame.rects.push(r(tab, glow, RectShape::TabGlow, M::RADIUS.min(tab.w / 2.0)));
        }
        // How full the agent's context window is, along the bottom edge.
        if let Some(pct) = view.context.get(i).copied().flatten() {
            let inner = (tab.w - 2.0 * CONTEXT_BAR_INSET).max(0.0);
            // (Above a team's line, where there is one.)
            let lift = if matches!(view.teams.get(i), Some(TeamMark::Lead { .. } | TeamMark::Member)) { TEAM_LINE + 1.0 } else { 0.0 };
            let bar = Rect { x: tab.x + CONTEXT_BAR_INSET, y: tab.y + tab.h - CONTEXT_BAR_H - lift, w: inner * f32::from(pct.min(100)) / 100.0, h: CONTEXT_BAR_H };
            let colour = if crate::agent::usage::context_is_high(pct) { palette::waiting() } else { palette::context_bar() };
            frame.rects.push(r(bar, colour, RectShape::RoundedAll, CONTEXT_BAR_H / 2.0));
        }

        let standalone = view.standalone.get(i) == Some(&true);
        if let Some(icon) = slot.icon {
            let agent_ink = |normal| if standalone { palette::waiting() } else if active { palette::active_title() } else { normal };
            match state {
                TabIcon::Prompt => draw_icon(Icon::Prompt, icon, palette::prompt_icon(), s, cache, frame),
                TabIcon::Agent(glyph) => {
                    draw_icon(glyph, icon, agent_ink(palette::title()), s, cache, frame);
                },
                TabIcon::Working { glyph, frame: phase } => {
                    // Use the existing padding, never extra title space. On crowded
                    // strips shrink the ring before it reaches the next tab.
                    let side = if glyph.is_some() { SPINNER_SIZE } else { icon.w };
                    let ring = centred(icon, side.min((tab.w - 2.0).max(1.0)));
                    if let Some(glyph) = glyph && ring.w >= 12.0 {
                        let colour = agent_ink(palette::card_body());
                        draw_icon(glyph, centred(icon, ring.w * (12.0 / SPINNER_SIZE)), colour, s, cache, frame);
                    }
                    if view.native_spinners {
                        spinner_slots.push(ring);
                    } else {
                        draw_icon(Icon::Spinner(phase), ring, palette::working(), s, cache, frame);
                    }
                },
                TabIcon::Marked { glyph, mark, .. } => {
                    let (cx, cy) = icon.centre();
                    let (x, y, d) = if let Some(glyph) = glyph {
                        let colour = agent_ink(palette::card_body());
                        let side = icon.w.min((tab.w - 2.0).max(1.0));
                        draw_icon(glyph, centred(icon, side), colour, s, cache, frame);
                        if icon.right() + 3.0 <= tab.right() {
                            (icon.right(), icon.y + icon.h, 5.0)
                        } else {
                            // On icon-only tabs the badge fits below the icon.
                            (cx, cy + 10.0, 4.0_f32.min(tab.w))
                        }
                    } else {
                        // A script or an exited agent has no icon to badge.
                        (cx, cy, WAITING_DOT.min(tab.w))
                    };
                    let dot = Rect { x: x - d / 2.0, y: y - d / 2.0, w: d, h: d };
                    frame.rects.push(r(dot, mark_colour(mark), RectShape::Circle, d / 2.0));
                },
            }
        }
        // A lead's chip stands in front of its tab.
        let mark = view.teams.get(i).unwrap_or(&TeamMark::None);
        let chip = crate::chrome::strip::chip_rect(slot, mark);
        if let (Some(chip), TeamMark::Lead { members, folded, hue }) = (chip, mark) {
            use crate::chrome::strip::{DOT, DOT_STEP, DOTS_GAP, DOTS_MAX, chip_label, pill_width};
            let (_, cy) = chip.centre();
            // The pill: how many, in the team's colour; amber, with how
            // many of them, when someone needs the user.
            let label = chip_label(members);
            let needs = members.iter().any(|d| matches!(d, Dot::Waiting | Dot::Failed));
            let pill = Rect { w: pill_width(&label), ..chip };
            frame.rects.push(r(pill, if needs { palette::waiting() } else { palette::team(*hue) }, RectShape::RoundedAll, pill.h / 2.0));
            centred_label(cache, &label, palette::strip(), pill, s, frame);
            if *folded {
                // Who is folded away, and how each stands.
                for (n, dot) in members.iter().take(DOTS_MAX).enumerate() {
                    let at = Rect { x: pill.right() + DOTS_GAP + n as f32 * DOT_STEP, y: cy - DOT / 2.0, w: DOT, h: DOT };
                    frame.rects.push(r(at, dot_colour(*dot), RectShape::Circle, DOT / 2.0));
                }
            }
        }
        let slot_title = slot.title;
        if let Some(mut title_rect) = slot_title.filter(|t| t.w > 0.0) {
            if let Some(badge) = standalone_badge(view, i, title_rect) {
                title_rect.w = badge.x - title_rect.x - 6.0;
                let mut fill = palette::waiting();
                fill.0[3] = 0.12;
                frame.rects.push(r(badge, fill, RectShape::RoundedAll, 5.0));
                centred_text(cache, "Standalone", palette::waiting(), badge, 10.5 * s, s, frame);
            }
            let (title_colour, folder_colour) = if active {
                (palette::active_title(), palette::active_folder())
            } else {
                (palette::title(), palette::folder())
            };
            let px = M::TITLE_PX * s;
            let (px, weight) = if active { (px, 600) } else { inactive_type(px, title_rect.w * s) };
            // Fitted so crowded tabs stay apart (none: icon only).
            let runs: Vec<UiRun> = std::mem::take(&mut labels[i])
                .into_iter()
                .map(|(text, folder)| UiRun { text, colour: if folder { folder_colour } else { title_colour }, weight })
                .collect();
            let top = ((title_rect.y + title_rect.h / 2.0) * s - line_height(px) / 2.0).round();
            let origin = [(title_rect.x * s).round(), top];
            layout_ui_text(cache, &runs, px, origin, title_rect.w * s, &mut frame.glyphs);
        }
        if let Some(close) = slot.close {
            if view.hovered == Some(StripHit::Close(i)) {
                frame.rects.push(r(close, palette::hover_button(), RectShape::Circle, 0.0));
            }
            let colour = if active { palette::active_control() } else { palette::control() };
            draw_icon(Icon::Close, centred(close, 9.0), colour, s, cache, frame);
        }
    }

    for (line, colour) in team_lines {
        frame.rects.push(r(line, colour, RectShape::Plain, 0.0));
    }

    for sep in &layout.separators {
        let w = s.round().max(1.0);
        frame.rects.push(RectInstance::shaped(
            (sep.x * s).round(),
            sep.y * s,
            w,
            sep.h * s,
            palette::separator(),
            RectShape::Plain,
            0.0,
        ));
    }

    if view.hovered == Some(StripHit::Plus) {
        frame.rects.push(r(layout.plus, palette::hover_button(), RectShape::Circle, 0.0));
    }
    draw_icon(Icon::Plus, centred(layout.plus, 12.0), palette::active_control(), s, cache, frame);

    let hover = view.hovered == Some(StripHit::SearchTabs);
    let fill = if hover { palette::row_selected() } else { palette::window_button() };
    frame.rects.push(r(layout.search, fill, RectShape::RoundedAll, 9.0));
    draw_icon(Icon::ChevronDown, centred(layout.search, 16.0), palette::card_body(), s, cache, frame);
    draw_agent_pill(view, layout, s, cache, frame);

    let inset = |rect: Rect| Rect { x: rect.x + 3.0, y: rect.y + 3.0, w: rect.w - 6.0, h: rect.h - 6.0 };
    for (kind, rect) in &layout.window_buttons {
        // Round and always there, as GNOME draws them; lighter under the pointer.
        let hovered = view.hovered == Some(StripHit::WindowButton(*kind));
        let fill = if hovered { palette::hover_button() } else { palette::window_button() };
        frame.rects.push(r(inset(*rect), fill, RectShape::Circle, 0.0));
        let icon = match kind {
            WindowButton::Minimise => Icon::Minimise,
            WindowButton::Maximise => Icon::Maximise,
            WindowButton::Close => Icon::Close,
        };
        draw_icon(icon, centred(*rect, 10.0), palette::active_control(), s, cache, frame);
    }
    spinner_slots
}

/// Keep Awake and Needs You share a hairline rim. Only the selected
/// half lights up, all the way to the boundary between the click targets.
fn draw_agent_pill(view: &StripView, layout: &StripLayout, s: f32, cache: &mut GlyphCache, frame: &mut Frame) {
    let (cup, inbox) = (layout.awake, layout.count);
    let (_, cy) = cup.centre();
    let pill = Rect { w: inbox.right() - cup.x, ..cup };
    let round = |r: Rect, c| RectInstance::shaped(r.x * s, r.y * s, r.w * s, r.h * s, c, RectShape::RoundedAll, r.h * s / 2.0);
    let edge = 1.0 / s;
    let inside = Rect { x: pill.x + edge, y: pill.y + edge, w: pill.w - 2.0 * edge, h: pill.h - 2.0 * edge };
    frame.rects.push(round(pill, palette::pill_edge()));
    frame.rects.push(round(inside, palette::active_tab()));

    let pinned = view.awake == AwakeIcon::Pinned;
    let cup_hover = view.hovered == Some(StripHit::KeepAwake) && !view.needs_you_open;
    let inbox_hover = view.hovered == Some(StripHit::NeedsYou);
    let cup_fill = if pinned { Some(palette::working()) } else { cup_hover.then(palette::hover_button) };
    let inbox_fill = if view.needs_you_open { Some(palette::row_selected()) } else { inbox_hover.then(palette::hover_button) };
    for (left, fill) in [(true, cup_fill), (false, inbox_fill)] {
        let Some(fill) = fill else { continue };
        let (x, end) = if left { (inside.x, inbox.x) } else { (inbox.x, inside.right()) };
        frame.rects.push(round(Rect { x, w: end - x, ..inside }, fill));
        // Square off the inner end of the segment at the divider.
        let r = inside.h / 2.0;
        let start = if left { end - r } else { x };
        frame.rects.push(RectInstance::shaped(start * s, inside.y * s, r * s, inside.h * s, fill, RectShape::Plain, 0.0));
    }
    if !pinned {
        frame.rects.push(RectInstance::shaped((inbox.x * s).round(), (cy - 8.0) * s, 1.0, 16.0 * s, palette::pill_edge(), RectShape::Plain, 0.0));
    }

    let cup_colour = match view.awake {
        AwakeIcon::Off if cup_hover => palette::active_title(),
        AwakeIcon::Off => palette::title(),
        AwakeIcon::Holding => palette::working(),
        AwakeIcon::Pinned => palette::strip(),
    };
    draw_icon(Icon::Awake, centred(cup, 16.0), cup_colour, s, cache, frame);

    // Centre the icon and badge as one unit, leaving room for "99+".
    let text = super::strip::count_label(layout.waiting);
    let compact = inbox.w < StripMetrics::INBOX_W;
    let (width, height, icon, gap) = match (compact, text.len()) {
        (true, 1) => (16.0, 16.0, 14.0, 4.0),
        (true, 2) => (22.0, 16.0, 14.0, 4.0),
        (true, _) => (30.0, 16.0, 0.0, 0.0),
        (false, 1) => (18.0, 18.0, 16.0, 6.0),
        (false, 2) => (24.0, 18.0, 16.0, 5.0),
        (false, _) => (30.0, 18.0, 16.0, 4.0),
    };
    let x = inbox.centre().0 - (icon + gap + width) / 2.0;
    let lit = view.needs_you_open || inbox_hover;
    if icon > 0.0 {
        let at = Rect { x, y: cy - icon / 2.0, w: icon, h: icon };
        let colour = if lit { palette::active_title() } else if layout.waiting > 0 { palette::card_body() } else { palette::title() };
        draw_icon(Icon::Inbox, at, colour, s, cache, frame);
    }
    let badge = Rect { x: x + icon + gap, y: cy - height / 2.0, w: width, h: height };
    let (bg, fg) = if layout.waiting > 0 { (palette::waiting(), palette::strip()) }
        else if lit { (palette::deny_button(), palette::active_title()) }
        else { (palette::hover_button(), palette::card_body()) };
    frame.rects.push(round(badge, bg));
    let px = if compact { 11.0 } else { 11.5 } * s;
    let first = frame.glyphs.len();
    let run = [UiRun { text, colour: fg, weight: 600 }];
    let w = layout_ui_text(cache, &run, px, [0.0, 0.0], badge.w * s, &mut frame.glyphs);
    for g in &mut frame.glyphs[first..] {
        g.pos[0] += (badge.centre().0 * s - w / 2.0).round();
        g.pos[1] += (cy * s - line_height(px) / 2.0).round();
    }
}

/// A tab title measured at one size and weight: its text as a tab reads
/// it (`name — folder`), each grapheme's byte range and width, how many of
/// them are its name and its separator, and an ellipsis's width.
pub struct Measured {
    pub text: String,
    pub graphemes: Vec<(std::ops::Range<usize>, f32)>,
    pub name_n: usize,
    pub sep_n: usize,
    pub ellipsis_w: f32,
}

impl Measured {
    fn measure(cache: &GlyphCache, title: &TabTitle, px: f32, weight: u16) -> Measured {
        use crate::chrome::fit::ELLIPSIS;
        let text = title.to_string();
        // One shaping, the ellipsis measured at its end.
        let mut graphemes = crate::render::ui_text::grapheme_widths(cache, &format!("{text}{ELLIPSIS}"), px, weight);
        let ellipsis_w = graphemes.pop().map_or(0.0, |g| g.1);
        let name_end = title.program.len();
        let name_n = graphemes.iter().filter(|(r, _)| r.start < name_end).count();
        let sep_n = if title.folder.is_empty() { 0 } else { graphemes.iter().filter(|(r, _)| r.start >= name_end && r.start < name_end + " — ".len()).count() };
        Measured { text, graphemes, name_n, sep_n, ellipsis_w }
    }

    /// Each grapheme's text and width.
    fn pieces(&self) -> Vec<(&str, f32)> {
        self.graphemes.iter().map(|(r, w)| (&self.text[r.clone()], *w)).collect()
    }
}

/// Tab titles measured lately (shaping them is what costs), so a redraw
/// does not measure them again. Past `MAX` they are all forgotten.
#[derive(Default)]
pub struct TitleWidths {
    measured: std::collections::HashMap<(String, u16, u32), std::rc::Rc<Measured>>,
}

impl TitleWidths {
    pub const MAX: usize = 300;

    /// `title` measured at `px` and `weight`, from memory when it can be.
    pub fn measure(&mut self, cache: &GlyphCache, title: &TabTitle, px: f32, weight: u16) -> std::rc::Rc<Measured> {
        let key = (title.to_string(), weight, px.to_bits());
        if let Some(m) = self.measured.get(&key) {
            return m.clone();
        }
        if self.measured.len() >= Self::MAX {
            self.measured.clear();
        }
        let m = std::rc::Rc::new(Measured::measure(cache, title, px, weight));
        self.measured.insert(key, m.clone());
        m
    }

    pub fn len(&self) -> usize {
        self.measured.len()
    }

    pub fn is_empty(&self) -> bool {
        self.measured.is_empty()
    }
}

/// A little to spare when a label is cut: kerning across a cut is not in
/// the sums. `px` is the text size.
fn cut_slack(px: f32) -> f32 {
    px * 0.08
}

/// The tab you are in's label in `room` (physical px): runs of text, each
/// whether it is the folder's (see [`crate::chrome::fit::fit_title`]).
pub fn label_active(widths: &mut TitleWidths, cache: &GlyphCache, title: &TabTitle, px: f32, room: f32) -> Vec<(String, bool)> {
    use crate::chrome::fit::{Piece, Title, fit_title, runs};
    let m = widths.measure(cache, title, px, 600);
    let g = m.pieces();
    let t = Title { graphemes: &g, name_n: m.name_n, sep_n: m.sep_n };
    let mut fit = fit_title(&t, m.ellipsis_w, room);
    if fit.pieces.contains(&Piece::Ellipsis) {
        fit = fit_title(&t, m.ellipsis_w, room - cut_slack(px));
    }
    runs(&g, &fit, m.name_n)
}

// Keep two-digit agent numbers legible even in the 16 px left on a
// crowded strip. Use identical metrics for fitting and drawing.
fn inactive_type(px: f32, room: f32) -> (f32, u16) {
    if room < 3.0 * px {
        (px * (12.5 / StripMetrics::TITLE_PX), 400)
    } else {
        (px, 500)
    }
}

/// The labels of tabs you are not in, `room` (physical px) wide, for
/// `titles`: every title the strip shows, so each label depends on what
/// else shows and not on which tab you are in (see
/// [`crate::chrome::fit::label_others`]).
pub fn label_others_in(widths: &mut TitleWidths, cache: &GlyphCache, titles: &[&TabTitle], px: f32, room: f32) -> Vec<Vec<(String, bool)>> {
    use crate::chrome::fit::{Title, label_others, runs};
    let (px, weight) = inactive_type(px, room);
    let measured: Vec<_> = titles.iter().map(|t| widths.measure(cache, t, px, weight)).collect();
    let pieces: Vec<Vec<(&str, f32)>> = measured.iter().map(|m| m.pieces()).collect();
    let texts: Vec<&str> = measured.iter().map(|m| m.text.as_str()).collect();
    let fitted: Vec<Title> = measured.iter().zip(&pieces).map(|(m, g)| Title { graphemes: g, name_n: m.name_n, sep_n: m.sep_n }).collect();
    let ellipsis_w = measured.first().map_or(0.0, |m| m.ellipsis_w);
    let fits = label_others(&texts, &fitted, ellipsis_w, room, cut_slack(px));
    fits.iter().zip(&pieces).zip(&measured).map(|((fit, g), m)| runs(g, fit, m.name_n)).collect()
}

/// Keep the whole status dot and the icon when there is no room for a label.
fn standalone_badge(view: &StripView, i: usize, title: Rect) -> Option<Rect> {
    (i == view.active && view.standalone.get(i) == Some(&true) && title.w >= 101.0).then(|| {
        Rect { x: title.right() - 68.0, y: title.centre().1 - 9.0, w: 68.0, h: 18.0 }
    })
}

/// What each tab's title shows, a list of runs a tab: none for a tab
/// folded away or too narrow for a title.
pub fn tab_labels(view: &StripView, layout: &StripLayout, scale: f32, cache: &GlyphCache, widths: &mut TitleWidths) -> Vec<Vec<(String, bool)>> {
    let px = StripMetrics::TITLE_PX * scale;
    let mut labels = vec![Vec::new(); layout.tabs.len()];
    let shown: Vec<usize> = (0..layout.tabs.len()).filter(|&i| layout.tabs[i].rect.w > 0.0 && i < view.titles.len()).collect();
    // Tabs you are not in all have the same room.
    let room = shown.iter().filter(|&&i| i != view.active).find_map(|&i| layout.tabs[i].title).map(|t| t.w * scale);
    if let Some(room) = room {
        let titles: Vec<&TabTitle> = shown.iter().map(|&i| &view.titles[i]).collect();
        for (&i, label) in shown.iter().zip(label_others_in(widths, cache, &titles, px, room)) {
            if i != view.active && layout.tabs[i].title.is_some() {
                labels[i] = label;
            }
        }
    }
    if let (Some(title), Some(rect)) = (view.titles.get(view.active), layout.tabs.get(view.active).and_then(|t| t.title).filter(|_| shown.contains(&view.active))) {
        let room = standalone_badge(view, view.active, rect).map_or(rect.w, |b| b.x - rect.x - 6.0);
        labels[view.active] = label_active(widths, cache, title, px, room * scale);
    }
    labels
}

/// Append a tooltip saying `text` (a line a line) for what is at
/// `anchor`, kept inside `window` (logical). Returns where it went.
pub fn draw_tip(text: &str, anchor: Rect, window: winit::dpi::LogicalSize<f32>, scale: f32, cache: &mut GlyphCache, frame: &mut Frame) -> Rect {
    use crate::chrome::tip::{TipMetrics as T, place};
    let s = scale;
    let px = StripMetrics::TITLE_PX * s;
    let lines: Vec<&str> = text.lines().collect();
    let widest = lines.iter().map(|line| crate::render::ui_text::grapheme_widths(cache, line, px, 400).iter().map(|g| g.1).sum::<f32>()).fold(0.0, f32::max) / s;
    let size = ((widest + 2.0 * T::PAD_X).ceil(), lines.len() as f32 * T::LINE_H + 2.0 * T::PAD_Y);
    let at = place(anchor, size, window);
    let rect = |r: Rect, colour: Rgba, radius: f32| RectInstance::shaped(r.x * s, r.y * s, r.w * s, r.h * s, colour, RectShape::RoundedAll, radius * s);
    let edge = Rect { x: at.x - 1.0, y: at.y - 1.0, w: at.w + 2.0, h: at.h + 2.0 };
    frame.rects.push(rect(edge, palette::separator(), T::RADIUS + 1.0));
    frame.rects.push(rect(at, palette::card(), T::RADIUS));
    // The first line bright (a tab's title), the rest dim (its folder).
    for (k, line) in lines.iter().enumerate() {
        let colour = if k == 0 { palette::active_title() } else { palette::dim() };
        let mid = at.y + T::PAD_Y + (k as f32 + 0.5) * T::LINE_H;
        let origin = [((at.x + T::PAD_X) * s).round(), (mid * s - line_height(px) / 2.0).round()];
        layout_ui_text(cache, &[UiRun { text: line.to_string(), colour, weight: 400 }], px, origin, (at.w - 2.0 * T::PAD_X) * s, &mut frame.glyphs);
    }
    at
}

/// A `size`-square rect centred in `rect`.
fn centred(rect: Rect, size: f32) -> Rect {
    let (cx, cy) = rect.centre();
    Rect { x: cx - size / 2.0, y: cy - size / 2.0, w: size, h: size }
}

/// Draw `icon` filling `at` (logical px), snapped to whole physical pixels.
pub(crate) fn draw_icon(icon: Icon, at: Rect, colour: Rgba, scale: f32, cache: &mut GlyphCache, frame: &mut Frame) {
    if let Some(g) = cache.icon(icon, at.w) {
        frame.glyphs.push(GlyphInstance::at(g, (at.x * scale).round(), (at.y * scale).round(), colour));
    }
}

/// Append the needs-you dropdown: a panel, section headers, and a row per
/// agent with the selected one highlighted. The panel and the lines around
/// the list go in `panel`; the cards, scrolled, in `body`, which is cut to
/// the list's viewport and must be drawn over `panel`.
#[allow(clippy::too_many_arguments)]
pub fn draw_needs_you(
    menu: &NeedsYouMenu,
    layout: &DropdownLayout,
    now: std::time::Instant,
    scale: f32,
    cache: &mut GlyphCache,
    panel: &mut Frame,
    body: &mut Frame,
) {
    type L = ListMetrics;
    let s = scale;
    let v = layout.viewport;
    body.clip = Some([v.x * s, v.y * s, v.w * s, v.h * s]);
    let frame = body;
    let rounded = |rect: Rect, colour: Rgba, radius: f32| {
        RectInstance::shaped(rect.x * s, rect.y * s, rect.w * s, rect.h * s, colour, RectShape::RoundedAll, radius * s)
    };
    let dot = |cx: f32, cy: f32, colour: Rgba| {
        let d = WAITING_DOT;
        RectInstance::shaped((cx - d / 2.0) * s, (cy - d / 2.0) * s, d * s, d * s, colour, RectShape::Circle, d / 2.0 * s)
    };


    let px = L::OPTION_PX * s;
    let small = 12.0 * s;
    let by = L::DETAIL_PX * s;
    let run = |text: &str, colour: Rgba, weight: u16| UiRun { text: text.to_string(), colour, weight };

    if let Some(edit) = &menu.editor {
        use super::inbox::{Action, EditorLayout};
        panel.rects.push(rounded(layout.panel, palette::active_tab(), 0.0));
        let EditorLayout { outer, field, submit, cancel, lines, start, visible: n } = edit.layout(layout.panel, cache, s);
        panel.rects.push(rounded(outer, palette::row(), L::CARD_RADIUS));
        let x = field.x;
        let right = field.right();
        let title = format!("{}   ·   {}", if edit.sharing() || edit.confirming() { edit.action.label().into() } else { edit.card.label() }, edit.card.title);
        line(cache, s, &[run(&title, palette::active_title(), 600)], 16.0 * s, x, outer.y + 27.0, right, &mut panel.glyphs);
        let reading = edit.action == Action::Inspect;
        let confirm = edit.confirming();
        for (k, text) in lines.iter().skip(start).take(n).enumerate() {
            line(cache, s, &[run(text, palette::card_body(), 400)], px, x, outer.y + 56.0 + 21.0 * k as f32, right, &mut panel.glyphs);
        }
        if lines.len() > n {
            let end = if reading { submit.x } else { cancel.x } - 8.0;
            let progress = if end - x > 125.0 {
                format!("Scroll   {}–{} of {}", start + 1, start + n, lines.len())
            } else {
                format!("{}/{}", start + n, lines.len())
            };
            list_line(cache, s, &[run(&progress, palette::title(), 400)], small, x, submit.centre().1, end, true, &mut panel.glyphs);
        }
        if confirm {
            panel.rects.push(rounded(cancel, palette::deny_button(), 8.0));
            centred_label(cache, "Cancel", palette::title(), cancel, s, panel);
            if let Some(warning) = edit.warning {
                line(cache, s, &[run(warning, palette::waiting(), 500)], by, x, submit.y - 14.0, right, &mut panel.glyphs);
            }
        }
        if !reading && !confirm {
            let warning = edit.limit_warning().or(edit.warning);
            let hint = warning.unwrap_or(match edit.action {
                Action::Keep | Action::Lesson | Action::Replace => "Up to 800 bytes. Use ⌘/Ctrl + Backspace to clear.",
                Action::Draft => "Copies your draft and opens the tab. Review and paste it there to send.",
                Action::Reply => "Sends a new message to this Codex conversation.",
                Action::Record => "Saved in local history. Reply to the agent separately in its tab.",
                Action::Resolve => "Record what fixed it. This only updates the local log.",
                _ => "",
            });
            line(
                cache,
                s,
                &[run(hint, if warning.is_some() { palette::waiting() } else { palette::title() }, 400)],
                by,
                x,
                field.y - 18.0,
                right,
                &mut panel.glyphs,
            );
            panel.rects.push(rounded(field, palette::inset(), 8.0));
            let draft = super::card_text::draft_tail(cache, &edit.draft, px, (field.w - 28.0) * s);
            let width =
                line(cache, s, &[run(&draft, palette::active_title(), 400)], px, x + 10.0, field.centre().1, right - 8.0, &mut panel.glyphs);
            let cursor = Rect { x: x + 12.0 + width / s, y: field.y + 11.0, w: 1.5, h: 20.0 };
            panel.rects.push(rounded(cursor, palette::close_button(), 1.0));
            if !edit.pending {
                panel.rects.push(rounded(cancel, palette::deny_button(), 8.0));
                centred_label(cache, "Cancel", palette::title(), cancel, s, panel);
            }
        }
        let enable = reading || confirm || (!edit.pending && edit.limit_warning().is_none() && !edit.draft.trim().is_empty());
        panel.rects.push(rounded(submit, if enable { palette::close_button() } else { palette::deny_button() }, 8.0));
        centred_label(cache, edit.submit_label(), if enable { palette::close_button_text() } else { palette::title() }, submit, s, panel);
        return;
    }
    if let Some(review) = &menu.review {
        use super::choice_review::{Action, Review};
        let p = review.panel;
        panel.rects.push(rounded(p, palette::card(), L::RADIUS));
        let (x, right) = (p.x + Review::PAD, p.right() - Review::PAD);
        line(cache, s, &[run(&review.title, palette::active_title(), 600)], px, x, p.y + 20.0, right - 105.0, &mut panel.glyphs);
        list_line(cache, s, &[run(&review.progress(), palette::dim(), 400)], small, right - 105.0, p.y + 20.0, right, true, &mut panel.glyphs);
        for (i, text) in review.visible().iter().enumerate() {
            line(cache, s, &[run(text, palette::title(), 400)], px, x, p.y + 45.0 + i as f32 * Review::LINE, right, &mut panel.glyphs);
        }
        for (action, rect, enabled) in review.controls() {
            let label = match action {
                Action::Back => "Back",
                Action::Previous => "←",
                Action::Next => "→",
                Action::Choose => review.verb,
            };
            let (fill, ink) = if action == Action::Choose && !menu.settling(review.pane, now) {
                (palette::close_button(), palette::close_button_text())
            } else {
                (palette::deny_button(), if enabled { palette::active_title() } else { palette::dim() })
            };
            panel.rects.push(rounded(rect, fill, 8.0));
            centred_label(cache, label, ink, rect, s, panel);
        }
        return;
    }
    panel.rects.push(rounded(layout.panel, palette::active_tab(), 0.0));
    let filters = layout.filters(&menu.items);
    if let Some(bounds) = layout.output_button(menu) {
        panel.rects.push(rounded(bounds, palette::hover_button(), 9.0));
        centred_label(cache, "Output   O", palette::card_body(), bounds, s, panel);
    }
    let heading_right = |r: Rect| filters.map_or(r.right() - 8.0, |[all, _]| all.x - 14.0);
    if let Some([all, changes]) = filters {
        let track = Rect { w: all.w + changes.w, ..all };
        if matches!(menu.items.first(), Some(ListItem::Nav(_))) {
            let cy = track.centre().1;
            if menu.changes_only {
                panel.rects.push(rounded(track, palette::close_button(), 9.0));
                let ink = palette::close_button_text();
                let icon = Rect { x: track.centre().0 - 48.0, y: cy - 6.0, w: 12.0, h: 12.0 };
                draw_icon(Icon::Close, icon, ink, s, cache, panel);
                line(cache, s, &[run("Clear filter", ink, 600)], by, icon.right() + 8.0, cy, track.right(), &mut panel.glyphs);
            } else {
                panel.rects.push(rounded(track, palette::hover_button(), 9.0));
                let ink = if menu.change_count > 0 { palette::close_button() } else { palette::title() };
                let icon = Rect { x: track.x + 10.0, y: cy - 8.0, w: 16.0, h: 16.0 };
                draw_icon(Icon::Filter, icon, ink, s, cache, panel);
                let label = if track.w >= 180.0 { "New & updated" } else { "Updates" };
                let count = menu.change_count.to_string();
                let w = (10.0 + count.len() as f32 * 8.0).max(22.0);
                let badge = Rect { x: track.right() - w - 7.0, y: cy - 9.0, w, h: 18.0 };
                panel.rects.push(rounded(badge, palette::active_tab(), 6.0));
                centred_text(cache, &count, ink, badge, small, s, panel);
                line(cache, s, &[run(label, palette::card_body(), 500)], by, icon.right() + 7.0, cy, badge.x - 4.0, &mut panel.glyphs);
            }
        } else {
            panel.rects.push(rounded(track, palette::deny_button(), track.h / 2.0));
            let selected = if menu.changes_only { changes } else { all };
            let selected = Rect { x: selected.x + 2.0, y: selected.y + 2.0, w: selected.w - 4.0, h: selected.h - 4.0 };
            panel.rects.push(rounded(selected, palette::hover_button(), selected.h / 2.0));
            let count = menu.change_count;
            let label = if changes.w > 100.0 { format!("New & updated  {count}") } else { format!("Updates  {count}") };
            let ink = |chosen| if chosen { palette::active_title() } else { palette::title() };
            centred_label(cache, "All", ink(!menu.changes_only), all, s, panel);
            centred_label(cache, &label, ink(menu.changes_only), changes, s, panel);
        }
    }
    let sharing = match menu.items.first() {
        Some(ListItem::Nav(nav)) => nav.shared.as_deref(),
        _ => None,
    };
    for ((i, item), rect) in menu.items.iter().enumerate().skip(layout.first).zip(&layout.items) {
        let right = if i == 0 && layout.above.is_none() { heading_right(*rect) } else { rect.right() - 8.0 };
        match item {
            // Laid out apart (`layout.plan`), below.
            ListItem::Plan(_) => {},
            ListItem::Nav(nav) => {
                let edge = if rect.w < 846.0 { right } else { rect.x + 140.0 };
                line(cache, s, &[run("Needs You", palette::active_title(), 600)], 21.0 * s, rect.x, rect.y + 26.0, edge, &mut frame.glyphs);
                for (view, label, bounds) in nav.tabs(*rect) {
                    let selected = menu.view == view;
                    if selected {
                        frame.rects.push(rounded(bounds, palette::row_selected(), 9.0));
                    }
                    centred_label(cache, &label, if selected { palette::active_title() } else { palette::title() }, bounds, s, frame);
                }
                if let Some(bar) = nav.search {
                    use super::inbox::search::Hit;
                    let search = &menu.search;
                    let parts = bar.layout(search, *rect);
                    let field = parts.field;
                    let cy = field.centre().1;
                    let focus = search.focused && search.open.is_none();
                    let ink = if focus { palette::working() } else { palette::title() };
                    frame.rects.push(rounded(field, if focus { ink } else { palette::pill_edge() }, 10.0));
                    frame.rects.push(rounded(Rect { x:field.x+1.0, y:field.y+1.0, w:field.w-2.0, h:field.h-2.0 }, palette::inset(), 9.0));
                    draw_icon(Icon::Search, Rect { x:field.x+12.0, y:cy-8.0, w:16.0, h:16.0 }, ink, s, cache, frame);
                    let start = field.x + 37.0;
                    let mut end = field.right() - 12.0;
                    if let Some(reset) = parts.reset {
                        draw_icon(Icon::Close, centred(reset, 12.0), palette::title(), s, cache, frame);
                        let count = format!("{} of {}",bar.hits, bar.total);
                        end = reset.x - 2.0;
                        end -= list_line(cache,s,&[run(&count,palette::title(),400)],small,start,cy,end,true,&mut frame.glyphs) + 10.0;
                    }
                    let typed = if search.query.is_empty() {
                        let prompt = if end-start < 225.0 { "Search" }
                            else if bar.memory { "Search saved decisions and lessons" }
                            else if end-start < 342.0 { "Search decisions and incidents" }
                            else { "Search decisions, incidents and lessons" };
                        line(cache,s,&[run(prompt,palette::title(),400)],14.0*s,start+2.0,cy,end,&mut frame.glyphs);
                        0.0
                    } else {
                        let tail = super::card_text::draft_tail(cache,&search.query,14.0*s,(end-start-3.0).max(0.0)*s);
                        list_line(cache,s,&[run(&tail,palette::active_title(),400)],14.0*s,start,cy,end,false,&mut frame.glyphs)
                    };
                    if focus {
                        frame.rects.push(rounded(Rect { x:start+typed, y:cy-8.0, w:1.5, h:16.0 }, ink, 0.6));
                    }
                    for (bounds,hit,label,selected) in parts.buttons {
                        let fill = if selected { palette::row_selected() } else { palette::hover_button() };
                        let fg = if selected { palette::working() } else { palette::card_body() };
                        frame.rects.push(rounded(bounds,fill,8.0));
                        let chevron = matches!(hit,Hit::Filter(_)) && bounds.w >= 101.0;
                        let area = if chevron {
                            draw_icon(Icon::ChevronDown, Rect { x:bounds.right()-21.0, y:bounds.centre().1-6.0,w:12.0,h:12.0 },fg,s,cache,frame);
                            Rect { w:bounds.w-16.0,..bounds }
                        } else { bounds };
                        centred_text(cache,label,fg,area,small,s,frame);
                    }
                }
                if let Some(shared) = &nav.shared {
                    let below = usize::from(nav.unsaved) + usize::from(nav.filtered_total.is_some());
                    let cy = rect.y + rect.h - 20.0 - 28.0 * below as f32;
                    frame.rects.push(dot(rect.x + 6.0, cy, palette::waiting()));
                    let mut message = vec![run(&shared.summary, palette::card_body(), 500)];
                    if rect.w > 510.0 {
                        message.push(run("     ·     Search tabs for “shared”", palette::title(), 400));
                    }
                    line(cache, s, &message, by, rect.x + 18.0, cy, rect.right(), &mut frame.glyphs);
                }
                if let Some(summary) = nav.filter_summary(menu.change_count, rect.w) {
                    let cy = rect.y + rect.h - if nav.unsaved { 48.0 } else { 20.0 };
                    line(cache, s, &[run(&summary, palette::card_body(), 400)], by, rect.x + 2.0, cy, rect.right(), &mut frame.glyphs);
                }
                if nav.unsaved {
                    let message = if nav.overflow {
                        "Log queue full · some updates were missed. Check the tabs.".into()
                    } else if let Some(title) = &nav.pending_pin {
                        format!("Retrying pin · {title}")
                    } else {
                        "Log not saved · retry edits. Automatic updates will retry.".into()
                    };
                    line(
                        cache,
                        s,
                        &[run(&message, palette::waiting(), 500)],
                        by,
                        rect.x,
                        rect.y + rect.h - 16.0,
                        rect.right(),
                        &mut frame.glyphs,
                    );
                }
            }
            ListItem::Entry(card) => {
                use super::inbox::Action;
                use crate::agent::inbox::Kind;
                let accent = match &card.record {
                    Some(r) if r.outcome.is_some() || r.acknowledged.is_some() => palette::title(),
                    Some(r) if r.kind == Kind::Incident => palette::failed(),
                    Some(_) => Rgba::from_hex(0xc0a3ff),
                    None if card.suggested => palette::working(),
                    None => palette::done(),
                };
                frame.rects.push(rounded(*rect, if menu.selected == Some(i) { palette::row_selected() } else { palette::row() }, L::CARD_RADIUS));
                let (x, right, cy) = (rect.x + 20.0, rect.right() - 20.0, rect.y + 24.0);
                let age = if card.at == 0 { 0.0 } else {
                    list_line(cache, s, &[run(&card.age(), palette::title(), 400)], by, x, cy, right, true, &mut frame.glyphs)
                };
                frame.rects.push(dot(x + 4.0, cy, accent));
                let title = if rect.w < 420.0
                    && matches!(card.related, super::inbox::related::Role::Target { .. })
                {
                    card.title.split_once("  ·  ").map_or(card.title.as_str(), |(kind, _)| kind)
                } else {
                    &card.title
                };
                let mut meta = vec![run(&card.label(), accent, 600)];
                if let Some(n) = card.pane.and_then(|id| sharing?.count(id)) {
                    meta.push(run(&format!("    ·    Shared ×{n}"), palette::title(), 400));
                }
                meta.push(run(&format!("    ·    {title}"), palette::title(), 400));
                line(
                    cache,
                    s,
                    &meta,
                    by,
                    x + 16.0,
                    cy,
                    right - age - 14.0,
                    &mut frame.glyphs,
                );
                for (k, text) in card.lines.iter().enumerate() {
                    let (ink, weight) = if k >= card.subject_lines {
                        (palette::card_body(), 400)
                    } else {
                        (palette::active_title(), card.subject_weight())
                    };
                    line(cache, s, &[run(text, ink, weight)], px, x, rect.y + 53.0 + 21.0 * k as f32, right, &mut frame.glyphs);
                }
                for (k, text) in card.background_lines.iter().rev().enumerate() {
                    line(
                        cache,
                        s,
                        &[run(text, palette::working(), 400)],
                        by,
                        x,
                        rect.y + rect.h - 72.0 - card.button_extra(rect.w) - 21.0 * k as f32,
                        right,
                        &mut frame.glyphs,
                    );
                }
                for (action, bounds) in card.actions(*rect) {
                    let primary = matches!(action, Action::Reply | Action::Acknowledge | Action::Keep | Action::Lesson | Action::UseDraft | Action::Enable);
                    let (bg, ink) = if primary { (accent, palette::close_button_text()) } else { (palette::deny_button(), palette::active_title()) };
                    frame.rects.push(rounded(bounds, bg, 8.0));
                    centred_label(cache, super::inbox::Card::action_label(action, bounds.w), ink, bounds, s, frame);
                }
            }
            ListItem::Team(head) => {
                // As in the strip: the team's pill, then its lead's name.
                let cy = rect.y + rect.h / 2.0 + 1.0;
                let pill = Rect { x: rect.x, y: cy - 9.0, w: crate::chrome::strip::pill_width(&head.pill), h: 18.0 };
                let asked = head.pill.contains(' ');
                frame.rects.push(rounded(pill, if asked { palette::waiting() } else { palette::team(head.hue) }, 9.0));
                centred_label(cache, &head.pill, palette::strip(), pill, s, frame);
                let runs = [run(&head.name, palette::active_title(), 600), run("   team", palette::dim(), 400)];
                line(cache, s, &runs, px, pill.right() + 8.0, cy, right, &mut frame.glyphs);
            },
            ListItem::Header(text) => {
                let primary = *text == "NEEDS YOU";
                let cy = rect.centre().1 - 1.0;
                if primary {
                    let big = if rect.h > L::HEADER_H { 23.0 } else { 17.0 };
                    line(cache, s, &[run("Needs You", palette::active_title(), 600)], big * s, rect.x, cy, right, &mut frame.glyphs);
                } else {
                    line(cache, s, &[run(text, palette::title(), 500)], small, rect.x + 2.0, cy, right, &mut frame.glyphs);
                }
                if i == 0 && right - rect.x >= 320.0 && menu.typing().is_none() {
                    let hint = if right - rect.x >= 590.0 { "↑ ↓   Select      ↵   Open session      O   Output      Tab   Filter      Esc   Hide" } else { "O   Output      Tab   Filter" };
                    list_line(cache, s, &[run(hint, palette::title(), 400)], by, rect.x + 145.0, cy, right, true, &mut frame.glyphs);
                }
            },
            ListItem::Row(row) => {
                use crate::agent::status::{Mark, Status};
                use crate::chrome::needs_you::{headline, is_compact, row_parts};
                // Every agent has a card of its own; the selected one is lit.
                let fill = if menu.selected == Some(i) { palette::row_selected() } else { palette::row() };
                frame.rects.push(rounded(*rect, fill, L::CARD_RADIUS));
                let parts = row_parts(*rect, row);
                let (x, right) = (rect.x + L::TEXT_X, rect.right() - L::TEXT_RIGHT);
                let waiting = row.status == Status::Waiting;
                let state = if waiting { mark_colour(row.mark) } else { palette::working() };
                frame.rects.push(dot(rect.x + L::DOT_X, parts.title_cy, state));
                let (head, mut place) = headline(row);
                if let Some(n) = sharing.and_then(|s| s.count(row.pane)) {
                    let mut label = format!("Shared ×{n}");
                    if let Some(text) = place { label.push_str(&format!(" · {text}")); }
                    place = Some(label);
                }
                use crate::chrome::needs_you::{context_bar, context_of};
                // How full it is, as a bar; anything else it has used, in words.
                let (full, spent) = row.usage.as_deref().map_or((None, None), context_of);
                let usage = || spent.map(|u| run(u, palette::dim(), 400));
                let warm = if row.usage_high { palette::waiting() } else { palette::title() };
                // The bar, ending at `right` on the line at `cy`: its number,
                // the bar, and what it measures. Returns the room it took.
                let bar = |cy: f32, cache: &mut GlyphCache, frame: &mut Frame| -> f32 {
                    let Some(pct) = full.filter(|_| right - x >= 105.0) else { return 0.0 };
                    let number = list_line(cache, s, &[run(&format!("{pct}%"), warm, 400)], by, x, cy, right, true, &mut frame.glyphs);
                    let (track, fill) = context_bar(right - number - 6.0, cy, pct);
                    frame.rects.push(rounded(track, palette::deny_button(), L::CTX_H / 2.0));
                    frame.rects.push(rounded(fill, if row.usage_high { palette::waiting() } else { palette::close_button() }, L::CTX_H / 2.0));
                    let label = if rect.w >= 460.0 { "Context" } else { "ctx" };
                    let label = list_line(cache, s, &[run(label, palette::title(), 400)], by, x, cy, track.x - 6.0, true, &mut frame.glyphs);
                    right - (track.x - 6.0 - label)
                };
                // How to take a grant back: at the right of the grant's
                // line, before its text, so a long rule never cuts it off.
                // Returns where the rest of the line must end.
                let take_back = |cy: f32, right: f32, cache: &mut GlyphCache, frame: &mut Frame| -> f32 {
                    if row.granted.is_none() {
                        return right;
                    }
                    right - list_line(cache, s, &[run(TAKE_BACK, palette::dim(), 400)], by, x, cy, right, true, &mut frame.glyphs) - 12.0
                };
                let waited = row.waiting_since.filter(|_| waiting).map(|t| format_waited(now.saturating_duration_since(t)));
                let compact = is_compact(row);
                // At the end of its first line: how long it has waited, or
                // (a line at work) how full it is.
                let meta_w = match &waited {
                    Some(waited) => {
                        let time = match row.mark {
                            Mark::Asking if rect.w >= 460.0 && waited != "now" => format!("Waiting {waited}"),
                            Mark::Done if rect.w >= 460.0 && waited != "now" => format!("{waited} ago"),
                            _ => waited.clone(),
                        };
                        let colour = if row.mark == Mark::Asking { state } else { palette::title() };
                        list_line(cache, s, &[run(&time, colour, 500)], by, x, parts.title_cy, right, true, &mut frame.glyphs)
                    },
                    None if compact => bar(parts.title_cy, cache, frame),
                    None => 0.0,
                };
                let title_right = if meta_w > 0.0 { right - meta_w - 12.0 } else { right };
                let title_right = if compact { take_back(parts.title_cy, title_right, cache, frame) } else { title_right };
                let mut runs = vec![run(&head, palette::active_title(), 600)];
                if compact && rect.w >= 760.0 && row.granted.is_none() {
                    let cy = parts.title_cy;
                    let task_end = x + rect.w * 0.35;
                    let agent_end = x + rect.w * 0.57;
                    let mut edge = right;
                    if waiting {
                        edge -= list_line(cache, s, &[run("Idle", palette::done(), 500)], by, agent_end, cy, title_right, true, &mut frame.glyphs) + meta_w + 28.0;
                    } else {
                        edge -= meta_w + 16.0;
                    }
                    line(cache, s, &runs, 15.0 * s, x, cy, task_end - 12.0, &mut frame.glyphs);
                    if let Some(place) = &place {
                        line(cache, s, &[run(place, palette::title(), 400)], by, task_end, cy, agent_end - 12.0, &mut frame.glyphs);
                    }
                    if let Some(used) = usage() {
                        line(cache, s, &[used], by, agent_end, cy, edge, &mut frame.glyphs);
                    }
                    continue;
                }
                if compact {
                    if let Some(used) = spent {
                        runs.push(run(&format!("   {used}"), palette::dim(), 400));
                    }
                    if let Some(place) = &place {
                        runs.push(run(&format!("   {place}"), palette::dim(), 400));
                    }
                    if let Some(granted) = &row.granted {
                        runs.push(run(&format!("   {}", granted_words(granted)), palette::dim(), 400));
                    }
                    if waiting {
                        // Whatever it was last heard to say, it is finished.
                        runs.push(run(&format!("   {}", crate::agent::hooks::FINISHED), palette::done(), 400));
                    }
                    line(cache, s, &runs, px, x, parts.title_cy, title_right, &mut frame.glyphs);
                    continue;
                }
                let size = if rect.w >= 460.0 { 17.0 } else { 15.0 };
                if rect.w >= 460.0 {
                    runs.push(run("  ↗", palette::title(), 400));
                }
                line(cache, s, &runs, size * s, x, parts.title_cy, title_right, &mut frame.glyphs);
                // Who and where: the lead of a team, its tab, how full it is.
                if let Some(cy) = parts.byline_cy {
                    let mut said: Vec<UiRun> = Vec::new();
                    let lead = row.team.as_ref().filter(|t| t.lead == row.pane).map(|t| run("Lead", palette::team(t.hue), 500));
                    let place = place.as_ref().map(|p| run(p, palette::title(), 400));
                    let taken = bar(cy, cache, frame);
                    let right = if taken > 0.0 { right - taken - 12.0 } else { right };
                    let right = take_back(cy, right, cache, frame);
                    let granted = row.granted.as_ref().map(|g| run(&granted_words(g), palette::dim(), 400));
                    for part in [lead, place, usage(), granted].into_iter().flatten() {
                        if !said.is_empty() {
                            said.push(run("  ·  ", palette::dim(), 400));
                        }
                        said.push(part);
                    }
                    let mut start = x;
                    if let Some(provider) = row.provider && right - x > 140.0 {
                        draw_icon(agent_glyph(provider.program()), Rect { x, y: cy - 7.0, w: 14.0, h: 14.0 }, palette::title(), s, cache, frame);
                        start += 20.0;
                    }
                    line(cache, s, &said, by, start, cy, right, &mut frame.glyphs);
                }
                // What it asks, in words to read; the dot says what kind.
                let asked = match row.mark {
                    Mark::Failed => palette::failed(),
                    Mark::Done => palette::done(),
                    Mark::Asking if row.policy == crate::agent::status::AnswerPolicy::ReviewInTab => palette::waiting(),
                    Mark::Asking => palette::active_title(),
                };
                for (cy, text) in &parts.ask {
                    line(cache, s, &[run(text, asked, 400)], L::ASK_PX * s, x, *cy, right, &mut frame.glyphs);
                }
                // What the permission is for, whole, set apart in a box.
                if let Some(inset) = parts.inset {
                    frame.rects.push(rounded(inset, palette::inset(), 7.0));
                    for (cy, text, always) in &parts.inset_lines {
                        let colour = if *always { palette::title() } else { palette::active_title() };
                        let face = if *always { Face::Interface } else { Face::Command };
                        let top = (*cy * s - line_height(by) / 2.0).round();
                        let origin = [((inset.x + 10.0) * s).round(), top];
                        layout_text(face, cache, &[run(text, colour, 400)], by, origin, (inset.w - 18.0) * s, &mut frame.glyphs);
                    }
                }
            },
        }
    }
    // Each team's rail, in its colour, down its cards.
    for (rail, hue) in &layout.rails {
        frame.rects.push(rounded(*rail, palette::team(*hue), L::RAIL_W / 2.0));
    }
    // The plan: a section of its own, with a meter for each limit. It and
    // the lines above and under the cards are not scrolled.
    let cards = frame;
    let frame = &mut *panel;
    if let (Some(rect), Some(ListItem::Plan(view))) = (layout.plan, menu.items.last()) {
        use crate::agent::usage::{PlanView, context_is_high};
        use crate::chrome::needs_you::plan_parts;
        let parts = plan_parts(rect, view);
        let d = parts.divider;
        frame.rects.push(RectInstance::shaped(d.x * s, d.y * s, d.w * s, (d.h * s).max(1.0), palette::hover_button(), RectShape::RoundedAll, 0.0));
        let right = rect.right() - 8.0;
        let heading = match view {
            PlanView::Limits(_) => "CLAUDE PLAN",
            PlanView::Spend(_) => "CLAUDE SPEND",
            PlanView::Accounts { codex_start: None, .. } => "CLAUDE USAGE",
            PlanView::Accounts { .. } => "ACCOUNT USAGE",
        };
        line(cache, s, &[run(heading, palette::dim(), 500)], small, rect.x + 8.0, parts.header.y + parts.header.h / 2.0 + 2.0, right, &mut frame.glyphs);
        for (meter, row) in view.meters().iter().zip(&parts.rows) {
            let cy = row.line.y + row.line.h / 2.0;
            line(cache, s, &[run(meter.label, palette::card_body(), 400)], by, row.line.x + 8.0, cy, row.track.x - 8.0, &mut frame.glyphs);
            frame.rects.push(rounded(row.track, palette::hover_button(), L::METER_H / 2.0));
            if row.fill.w > 0.0 {
                let colour = if context_is_high(meter.used_pct.min(100.0) as u8) { palette::waiting() } else { palette::close_button() };
                frame.rects.push(rounded(row.fill, colour, L::METER_H / 2.0));
            }
            let mut runs = vec![run(&meter.percentage(), palette::active_title(), 500)];
            if let Some(note) = &meter.note {
                runs.push(run(&format!("  {note}"), palette::dim(), 400));
            }
            line(cache, s, &runs, by, row.track.right() + 12.0, cy, row.line.right() - 4.0, &mut frame.glyphs);
        }
        if let (Some(text), Some(row)) = (view.spend(), parts.rows.last()) {
            line(cache, s, &[run(text, palette::active_title(), 400)], px, row.line.x + 8.0, row.line.centre().1, row.line.right() - 8.0, &mut frame.glyphs);
        }
    }
    if let Some(above) = layout.above {
        let label = if layout.above_count == 0 { "More above".to_string() } else { format!("{} above", layout.above_count) };
        line(cache, s, &[run(&label, palette::dim(), 400)], px, above.x + 4.0, above.y + above.h / 2.0, heading_right(above), &mut frame.glyphs);
    }
    if let Some(footer) = layout.footer {
        let text = match (layout.hidden, layout.more_below) {
            (0, true) => "More below".to_string(),
            (0, false) if menu.changes_only => "No new or updated cards".to_string(),
            (0, false) => EMPTY_TEXT.to_string(),
            (n, _) => format!("+{n} more"),
        };
        line(cache, s, &[run(&text, palette::dim(), 400)], px, footer.x + 8.0, footer.y + footer.h / 2.0, if layout.more_below { footer.right() - 8.0 } else { heading_right(footer) }, &mut frame.glyphs);
    }
    let frame = cards;
    // A question's choices: numbered, one a line, then the way to type.
    for (rects, item) in layout.choices.iter().zip(menu.items.iter().skip(layout.first)) {
        let ListItem::Row(row) = item else { continue };
        for (i, rect) in rects.iter().enumerate() {
            let ticked = row.ticked.as_ref().is_some_and(|t| t.get(i) == Some(&true));
            let is_done = row.ticked.is_some() && i == row.choices.len();
            let is_other = i >= row.choices.len() && !is_done;
            if let (true, Some((_, typed))) = (is_other, menu.typing().filter(|(pane, _)| *pane == row.pane)) {
                // An answer being typed here: the end of it, and a caret.
                frame.rects.push(rounded(*rect, palette::hover_button(), 8.0));
                let (x, cy, right) = (rect.x + 10.0, rect.y + rect.h / 2.0, rect.right() - 10.0);
                let w = if typed.is_empty() {
                    line(cache, s, &[run("Type your answer, then Enter", palette::dim(), 400)], px, x + 4.0, cy, right, &mut frame.glyphs);
                    0.0
                } else {
                    let tail = super::card_text::draft_tail(cache, typed, px, (right - x - 4.0) * s);
                    line(cache, s, &[run(&tail, palette::active_title(), 400)], px, x, cy, right, &mut frame.glyphs) / s
                };
                let caret_h = 15.0;
                frame.rects.push(RectInstance::shaped((x + w + 1.0) * s, (cy - caret_h / 2.0) * s, (1.5 * s).min(2.0), caret_h * s, palette::close_button(), RectShape::Plain, 0.0));
                continue;
            }
            let fill = if ticked { palette::close_button() } else { palette::deny_button() };
            frame.rects.push(rounded(*rect, fill, 8.0));
            let (label, colour) = match row.choices.get(i) {
                Some(option) if ticked => (option.as_str(), palette::close_button_text()),
                Some(option) => (option.as_str(), palette::active_title()),
                None if is_done => ("Done", palette::active_title()),
                None => ("Other… (type an answer)", palette::card_body()),
            };
            let review = row.lines.as_ref().and_then(|l| l.shortened.get(i)) == Some(&true);
            if review && (layout.panel.w < 220.0 || layout.panel.h < 120.0) {
                let cy = rect.y + L::CHOICE_H / 2.0;
                line(cache, s, &[run("Enlarge to review", palette::waiting(), 500)], small, rect.x + 6.0, cy, rect.right() - 4.0, &mut frame.glyphs);
                continue;
            }
            let key = Rect {
                x: rect.x + L::CHOICE_TEXT_X,
                y: rect.y + (L::CHOICE_H - L::CHOICE_KEY) / 2.0,
                w: L::CHOICE_KEY, h: L::CHOICE_KEY,
            };
            let ink = if ticked { palette::close_button_text() } else { palette::card_body() };
            let key_fill = if ticked { palette::active_title() } else { palette::inset() };
            frame.rects.push(rounded(key, key_fill, 5.0));
            centred_label(cache, &(i + 1).to_string(), ink, key, s, frame);
            let left = key.x + L::CHOICE_INDENT;
            // A long option's text runs on, under its first line.
            let fallback;
            let lines = match row.lines.as_ref().and_then(|l| l.choices.get(i)) {
                Some(lines) => lines,
                None => {
                    fallback = super::needs_you::choice_lines(label, i + 1);
                    &fallback
                },
            };
            for (n, text) in lines.iter().enumerate() {
                let cy = rect.y + L::CHOICE_H / 2.0 + n as f32 * L::CHOICE_LINE_H;
                if n == 0 {
                    let prefix = if review { "Review  " } else { "" };
                    let runs = [run(prefix, if ticked { ink } else { palette::waiting() }, 500), run(text, colour, if is_done { 500 } else { 400 })];
                    line(cache, s, &runs, px, left, cy, rect.right() - L::CHOICE_TEXT_RIGHT, &mut frame.glyphs);
                } else {
                    line(cache, s, &[run(text, colour, 400)], px, left, cy, rect.right() - L::CHOICE_TEXT_RIGHT, &mut frame.glyphs);
                }
            }
        }
    }
    // Permission rows: answer without leaving the tab you're in.
    for (k, buttons) in layout.buttons.iter().enumerate() {
        let Some(answer) = buttons else { continue };
        let ListItem::Row(row) = &menu.items[layout.first + k] else { continue };
        let settling = menu.settling(row.pane, now);
        let ink = if settling { palette::dim() } else { palette::active_title() };
        frame.rects.push(rounded(answer.deny, palette::deny_button(), 8.0));
        centred_label(cache, "Deny", ink, answer.deny, s, frame);
        if !layout.approval_visible(k, row) {
            // The affirmative targets now open the full request in its tab.
            let r = answer.allow;
            let end = answer.always.or(answer.hour).filter(|b| b.y == r.y).unwrap_or(r);
            let r = Rect { w: end.right() - r.x, ..r };
            frame.rects.push(rounded(r, palette::deny_button(), 8.0));
            centred_label(cache, if r.w >= 105.0 { "Review in tab" } else { "Open tab" }, palette::active_title(), r, s, frame);
            continue;
        }
        let (fill, text) = if settling { (palette::deny_button(), ink) } else { (palette::close_button(), palette::close_button_text()) };
        frame.rects.push(rounded(answer.allow, fill, 8.0));
        let once = if answer.allow.w >= 95.0 { "Allow once" } else { "Allow" };
        centred_label(cache, once, text, answer.allow, s, frame);
        if let Some(hour) = answer.hour {
            frame.rects.push(rounded(hour, palette::deny_button(), 8.0));
            centred_label(cache, "For 1 hour", ink, hour, s, frame);
        }
        if let Some(always) = answer.always {
            frame.rects.push(rounded(always, palette::deny_button(), 8.0));
            centred_label(cache, "Always allow", ink, always, s, frame);
        }
    }
}

/// One line of text whose middle sits at `cy`: from `x`, or (`from_right`)
/// ending at `right`. Returns its width, in logical px.
#[allow(clippy::too_many_arguments)]
fn list_line(cache: &mut GlyphCache, s: f32, runs: &[UiRun], size: f32, x: f32, cy: f32, right: f32, from_right: bool, glyphs: &mut Vec<GlyphInstance>) -> f32 {
    let top = (cy * s - line_height(size) / 2.0).round();
    if !from_right {
        return layout_ui_text(cache, runs, size, [(x * s).round(), top], (right - x) * s, glyphs) / s;
    }
    let mut made = Vec::new();
    let w = layout_ui_text(cache, runs, size, [0.0, top], (right - x) * s, &mut made);
    let dx = (right * s - w).round();
    glyphs.extend(made.into_iter().map(|mut g| {
        g.pos[0] += dx;
        g
    }));
    w / s
}

/// The same from `x`, returning its width in physical px.
#[allow(clippy::too_many_arguments)]
pub(crate) fn line(cache: &mut GlyphCache, s: f32, runs: &[UiRun], size: f32, x: f32, cy: f32, right: f32, glyphs: &mut Vec<GlyphInstance>) -> f32 {
    list_line(cache, s, runs, size, x, cy, right, false, glyphs) * s
}

/// Append the find bar: the query, a caret, and `label` at the right.
pub fn draw_find(query: &str, label: &str, rect: Rect, scale: f32, cache: &mut GlyphCache, frame: &mut Frame) {
    let s = scale;
    frame.rects.push(RectInstance::shaped(rect.x * s, rect.y * s, rect.w * s, rect.h * s, palette::card(), RectShape::RoundedAll, 10.0 * s));
    let px = StripMetrics::TITLE_PX * s;
    let top = ((rect.y + rect.h / 2.0) * s - line_height(px) / 2.0).round();
    let run = |text: &str, colour: Rgba| [UiRun { text: text.to_string(), colour, weight: 400 }];
    // The count, right-aligned.
    let mut count = Vec::new();
    let count_w = layout_ui_text(cache, &run(label, palette::dim()), px, [0.0, top], rect.w * s, &mut count);
    let count_x = ((rect.right() - 12.0) * s - count_w).round();
    frame.glyphs.extend(count.into_iter().map(|mut g| {
        g.pos[0] += count_x;
        g
    }));
    let left = ((rect.x + 12.0) * s).round();
    let room = (count_x - 10.0 * s - left).max(0.0);
    let typed = if query.is_empty() {
        layout_ui_text(cache, &run("Find", palette::dim()), px, [left, top], room, &mut frame.glyphs);
        0.0
    } else {
        layout_ui_text(cache, &run(query, palette::active_title()), px, [left, top], room, &mut frame.glyphs)
    };
    // The caret, after what is typed.
    let caret_h = 16.0 * s;
    let caret_y = (rect.y + rect.h / 2.0) * s - caret_h / 2.0;
    frame.rects.push(RectInstance::shaped(left + typed.min(room) + 1.0, caret_y, (1.5 * s).min(2.0), caret_h, palette::close_button(), RectShape::Plain, 0.0));
}

pub(crate) fn update_dot(search: Rect, s: f32, frame: &mut Frame) {
    for (r, colour) in [(5.0, palette::strip()), (3.5, palette::working())] {
        frame.rects.push(RectInstance::shaped(
            (search.right() - 3.0 - r) * s, (search.y + 3.0 - r) * s, 2.0 * r * s,
            2.0 * r * s, colour, RectShape::Circle, 0.0,
        ));
    }
}

pub(crate) fn draw_updates(
    page: &super::updates::Page, anchor: Rect, updates: &crate::updates::Updates,
    s: f32, cache: &mut GlyphCache, frame: &mut Frame,
) {
    use super::updates::{Action, Layout};
    let layout = Layout::new(anchor);
    let panel = layout.panel;
    let rounded = |r: Rect, ink, radius: f32| RectInstance::shaped(
        r.x*s, r.y*s, r.w*s, r.h*s, ink, RectShape::RoundedAll, radius*s,
    );
    let outside = |r: Rect, n: f32| Rect { x: r.x-n, y: r.y-n, w: r.w+2.0*n, h: r.h+2.0*n };
    frame.rects.push(rounded(outside(panel,1.0), palette::pill_edge(), 13.0));
    frame.rects.push(rounded(panel, palette::card(), 12.0));
    for (action, button) in [(Action::Back, layout.back), (Action::Check, layout.check), (Action::Toggle, layout.daily), (Action::Notes, layout.notes)] {
        if page.focus == Some(action) {
            frame.rects.push(rounded(outside(button,3.0), palette::working(), 10.0));
            frame.rects.push(rounded(outside(button,1.5), palette::card(), 9.0));
        }
    }
    let label = |text: &str, colour, weight| [UiRun { text: text.into(), colour, weight }];
    let left = layout.daily.x;
    let right = layout.daily.right();
    centred_label(cache, "‹ Tabs", palette::title(), layout.back, s, frame);
    list_line(cache,s,&label(concat!("Ridge ", env!("CARGO_PKG_VERSION")),palette::title(),500),
        12.0*s,layout.back.right()+4.0,layout.back.centre().1,right,true,&mut frame.glyphs);
    let ink = if updates.available() { palette::working() } else { palette::active_title() };
    line(cache,s,&label(&updates.status(), ink, 600),15.0*s,left,panel.y+58.0,right,&mut frame.glyphs);
    let cy = layout.daily.centre().1;
    if updates.can_schedule() {
        let toggle = Rect {x:right-36.0, y:cy-10.0, w:36.0, h:20.0};
        let on = updates.daily();
        frame.rects.push(rounded(toggle, if on {palette::working()} else {palette::deny_button()},10.0));
        let knob = Rect {x:toggle.x + if on {18.0} else {2.0}, y:cy-8.0,w:16.0,h:16.0};
        frame.rects.push(rounded(knob, if on {palette::strip()} else {palette::active_title()},8.0));
        line(cache,s,&label("Check GitHub daily",palette::card_body(),400),13.0*s,left,cy,toggle.x-8.0,&mut frame.glyphs);
    } else {
        line(cache,s,&label("Daily checks are off for this run",palette::title(),400),12.5*s,left,cy,right,&mut frame.glyphs);
    }
    let (check, notes) = (layout.check,layout.notes);
    let busy = updates.checking();
    frame.rects.push(rounded(check, if busy {palette::deny_button()} else {palette::working()},8.0));
    frame.rects.push(rounded(notes,palette::deny_button(),8.0));
    centred_label(cache,if busy {"Checking…"} else {"Check now"}, if busy {palette::title()} else {palette::strip()},check,s,frame);
    centred_label(cache,if notes.w < 115.0 {"Notes ↗"} else {"Release notes ↗"},palette::active_title(),notes,s,frame);
}

/// Draw matching tabs and return when the first visible age needs a refresh.
pub fn draw_tab_search(
    menu: &super::tab_search::TabSearch, layout: &super::tab_search::SearchLayout,
    now: Instant, icons: &[TabIcon], s: f32, cache: &mut GlyphCache, frame: &mut Frame,
) -> Option<Instant> {
    let mut next_age = None;
    let rect = |r: Rect, colour: Rgba, radius: f32| {
        RectInstance::shaped(r.x * s, r.y * s, r.w * s, r.h * s, colour, RectShape::RoundedAll, radius * s)
    };
    let p = layout.panel;
    let edge = Rect { x: p.x - 1.0, y: p.y - 1.0, w: p.w + 2.0, h: p.h + 2.0 };
    frame.rects.push(rect(edge, palette::pill_edge(), 13.0));
    frame.rects.push(rect(p, palette::card(), 12.0));
    let text = |value: &str, colour, weight| [UiRun { text: value.to_string(), colour, weight }];
    let cy = p.y + 24.0;
    let left = p.x + 40.0;
    let right = p.right() - 16.0;
    draw_icon(Icon::Search, Rect { x: p.x + 15.0, y: cy - 8.0, w: 16.0, h: 16.0 }, palette::title(), s, cache, frame);
    let count = match (menu.query.is_empty(), menu.results.len()) {
        (true, 1) => "1 tab".to_string(),
        (true, n) => format!("{n} tabs"),
        (false, n) => format!("{n} of {}", menu.total),
    };
    let end = layout.clear.map_or(right, |r| r.x - 4.0);
    let count_w = list_line(cache, s, &text(&count, palette::title(), 400), 11.5 * s, left, cy, end, true, &mut frame.glyphs);
    if let Some(clear) = layout.clear {
        draw_icon(Icon::Close, centred(clear, 12.0), palette::title(), s, cache, frame);
    }
    let limit = (end - count_w - 14.0).max(left);
    let px = 14.0 * s;
    let typed = if menu.query.is_empty() {
        line(cache, s, &text("Search tabs", palette::title(), 400), px, left, cy, limit, &mut frame.glyphs);
        0.0
    } else {
        // Keep the part being edited visible when a query outgrows the field.
        let mut room = (limit - left) * s;
        let mut start = menu.query.len();
        for (range, width) in crate::render::ui_text::grapheme_widths(cache, &menu.query, px, 400).into_iter().rev() {
            room -= width;
            if room < 0.0 { break; }
            start = range.start;
        }
        line(cache, s, &text(&menu.query[start..], palette::active_title(), 400), px, left, cy, limit, &mut frame.glyphs) / s
    };
    frame.rects.push(rect(Rect { x: left + typed, y: cy - 8.0, w: 1.4, h: 16.0 }, palette::working(), 0.6));
    use super::tab_search::TabFilter;
    let track = Rect { w: layout.all.w + layout.recent.w, ..layout.all };
    frame.rects.push(rect(track, palette::deny_button(), track.h / 2.0));
    for (scope, button, label) in [(TabFilter::All, layout.all, "All"), (TabFilter::Recent, layout.recent, "Recent")] {
        let chosen = scope == menu.scope;
        if chosen {
            let fill = Rect { x: button.x + 2.0, y: button.y + 2.0, w: button.w - 4.0, h: button.h - 4.0 };
            frame.rects.push(rect(fill, palette::hover_button(), fill.h / 2.0));
        }
        centred_label(cache, label, if chosen { palette::active_title() } else { palette::title() }, button, s, frame);
    }
    if let Some(button) = layout.updates() {
        let title = if menu.update_available && button.w >= 112.0 { "Update available" } else { "Updates" };
        let ink = if menu.update_available { palette::working() } else { palette::card_body() };
        list_line(cache, s, &text(title, ink, 500), 12.5*s, button.x, button.centre().1, right, true, &mut frame.glyphs);
        if button.x - track.right() >= 89.0 {
            line(cache, s, &text("Tab to switch", palette::title(), 400), 11.5*s, track.right()+10.0, track.centre().1, button.x, &mut frame.glyphs);
        }
    }
    if layout.rows.is_empty() {
        let message = match (menu.scope, menu.total) {
            (TabFilter::Recent, 0) => "No recent tabs yet",
            (TabFilter::Recent, _) => "No matching recent tabs",
            _ => "No matching tabs",
        };
        centred_label(cache, message, palette::title(), layout.empty_row(), s, frame);
    }
    for &(at, r) in &layout.rows {
        let i = menu.results[at];
        let tab = &menu.tabs[i];
        let (_, y) = r.centre();
        if at == menu.selected {
            frame.rects.push(rect(r, palette::row_selected(), 8.0));
        }
        let (icon, colour) = match icons.get(i).copied().unwrap_or(TabIcon::Prompt) {
            TabIcon::Prompt => (Icon::Prompt, None),
            TabIcon::Agent(glyph) => (glyph, None),
            TabIcon::Working { glyph, .. } => (glyph.unwrap_or(Icon::Prompt), Some(palette::working())),
            TabIcon::Marked { glyph, mark, .. } => (glyph.unwrap_or(Icon::Prompt), Some(mark_colour(mark))),
        };
        draw_icon(icon, Rect { x: p.x + 15.0, y: y - 8.0, w: 16.0, h: 16.0 }, palette::card_body(), s, cache, frame);
        if let Some(colour) = colour {
            frame.rects.push(rect(Rect { x: p.x + 27.0, y: y + 5.0, w: 6.0, h: 6.0 }, colour, 3.0));
        }
        let (label, ink) = if menu.active == Some(tab.id) {
            ("Current".to_string(), palette::working())
        } else {
            ((i + 1).to_string(), palette::title())
        };
        let age = tab.interaction_age(now);
        let label_y = if age.is_some() { y - 8.0 } else { y };
        let label_w = list_line(cache, s, &text(&label, ink, 500), 11.5 * s, left, label_y, right - 4.0, true, &mut frame.glyphs);
        let age_w = if let Some((value, due)) = age {
            next_age = Some(due.min(next_age.unwrap_or(due)));
            list_line(cache, s, &text(&value, palette::title(), 400), 11.5 * s, left, y + 9.0, right - 4.0, true, &mut frame.glyphs)
        } else {
            0.0
        };
        let limit = right - label_w.max(age_w) - 16.0;
        let detail = match (tab.agent.is_empty(), tab.folder.is_empty()) {
            (true, _) => tab.folder.clone(),
            (_, true) => tab.agent.clone(),
            _ => format!("{}  ·  {}", tab.agent, tab.folder),
        };
        let detail = match tab.shared {
            Some(n) => format!("Shared checkout ×{n}  ·  {detail}"),
            None => detail,
        };
        let ty = if detail.is_empty() { y } else { y - 8.0 };
        line(cache, s, &text(&tab.title, palette::active_title(), 500), 13.0 * s, left, ty, limit, &mut frame.glyphs);
        if !detail.is_empty() {
            line(cache, s, &text(&detail, palette::title(), 400), 11.5 * s, left, y + 9.0, limit, &mut frame.glyphs);
        }
    }
    if let Some(thumb) = layout.thumb {
        frame.rects.push(rect(thumb, palette::folder(), 1.5));
    }
    next_age
}

/// Append a tab's menu.
pub fn draw_popup(popup: &crate::chrome::popup::Popup, layout: &crate::chrome::popup::PopupLayout, scale: f32, cache: &mut GlyphCache, frame: &mut Frame) {
    use crate::chrome::popup::Line;
    use crate::chrome::strip::Dot;
    let s = scale;
    let rect = |r: Rect, colour: Rgba, shape: RectShape, radius: f32| RectInstance::shaped(r.x * s, r.y * s, r.w * s, r.h * s, colour, shape, radius * s);
    let panel = layout.panel;
    let edge = Rect { x: panel.x - 1.0, y: panel.y - 1.0, w: panel.w + 2.0, h: panel.h + 2.0 };
    frame.rects.push(rect(edge, palette::separator(), RectShape::RoundedAll, 11.0));
    frame.rects.push(rect(panel, palette::card(), RectShape::RoundedAll, 10.0));
    let px = StripMetrics::TITLE_PX * s;
    for (i, (line, row)) in popup.lines.iter().zip(&layout.rows).enumerate() {
        let top = ((row.y + row.h / 2.0) * s - line_height(px) / 2.0).round();
        let text = |text: &str, colour: Rgba, x: f32, room: f32, glyphs: &mut Vec<_>, cache: &mut GlyphCache| {
            layout_ui_text(cache, &[UiRun { text: text.to_string(), colour, weight: 400 }], px, [(x * s).round(), top], room * s, glyphs)
        };
        match line {
            Line::Rule => {
                let y = row.y + row.h / 2.0;
                frame.rects.push(rect(Rect { x: panel.x, y, w: panel.w, h: 1.0 }, palette::separator(), RectShape::Plain, 0.0));
            },
            Line::Note(note) => {
                text(note, palette::dim(), row.x + 10.0, row.w - 20.0, &mut frame.glyphs, cache);
            },
            Line::Pick { label, hint, dot, .. } => {
                if popup.hovered == Some(i) {
                    frame.rects.push(rect(*row, palette::hover_button(), RectShape::RoundedAll, 6.0));
                }
                let mut x = row.x + 10.0;
                if let Some(dot) = dot {
                    let colour = match dot {
                        Dot::Idle => palette::dim(),
                        Dot::Working => palette::working(),
                        Dot::Waiting => palette::waiting(),
                        Dot::Done => palette::done(),
                        Dot::Failed => palette::failed(),
                    };
                    let d = WAITING_DOT;
                    frame.rects.push(rect(Rect { x, y: row.y + (row.h - d) / 2.0, w: d, h: d }, colour, RectShape::Circle, d / 2.0));
                    x += d + 9.0;
                }
                // The hint, right-aligned; the label gets the rest.
                let mut hint_glyphs = Vec::new();
                let hint_w = text(hint, palette::dim(), 0.0, row.w, &mut hint_glyphs, cache) / s;
                let hint_x = row.right() - 10.0 - hint_w;
                frame.glyphs.extend(hint_glyphs.into_iter().map(|mut g| {
                    g.pos[0] += (hint_x * s).round();
                    g
                }));
                text(label, palette::active_title(), x, (hint_x - 10.0 - x).max(0.0), &mut frame.glyphs, cache);
            },
        }
    }
}

/// Append the earlier-runs table.
pub fn draw_history(
    menu: &crate::chrome::history_list::HistoryMenu,
    layout: &crate::chrome::history_list::HistoryLayout,
    scale: f32,
    cache: &mut GlyphCache,
    frame: &mut Frame,
) {
    use crate::chrome::history_list::{HistoryMetrics as M, Item};
    let s = scale;
    let rounded = |rect: Rect, colour: Rgba, radius: f32| {
        RectInstance::shaped(rect.x * s, rect.y * s, rect.w * s, rect.h * s, colour, RectShape::RoundedAll, radius * s)
    };
    frame.rects.push(rounded(layout.panel, palette::card(), M::RADIUS));
    let px = StripMetrics::TITLE_PX * s;
    let small = 10.5 * s;
    let mut line = |runs: &[UiRun], size: f32, x: f32, cy: f32, right: f32, glyphs: &mut Vec<GlyphInstance>| {
        let origin = [(x * s).round(), (cy * s - line_height(size) / 2.0).round()];
        layout_ui_text(cache, runs, size, origin, (right - x) * s, glyphs);
    };
    let run = |text: &str, colour: Rgba, weight: u16| UiRun { text: text.to_string(), colour, weight };
    let mid = |rect: &Rect| rect.y + rect.h / 2.0;
    let title = &layout.title;
    line(&[run("REOPEN EARLIER WINDOWS", palette::dim(), 500)], small, title.x + 8.0, mid(title), title.right() - 8.0, &mut frame.glyphs);
    for (i, (item, rect)) in menu.items.iter().enumerate().skip(layout.first).zip(&layout.rows).map(|((i, item), rect)| (i, (item, rect))) {
        let selected = menu.selected == Some(i);
        if selected {
            frame.rects.push(rounded(*rect, palette::hover_button(), 8.0));
        }
        let right = rect.right() - 8.0;
        match item {
            Item::Run { when, summary, .. } => {
                // The date, how much it held, and what choosing it does.
                let action = "Reopen all";
                let action_x = right - 70.0;
                let runs = [run(when, palette::active_title(), 500), run(&format!("   {summary}"), palette::dim(), 400)];
                line(&runs, px, rect.x + 8.0, mid(rect), action_x - 8.0, &mut frame.glyphs);
                let colour = if selected { palette::working() } else { palette::dim() };
                line(&[run(action, colour, 500)], px, action_x, mid(rect), right, &mut frame.glyphs);
            },
            Item::Tab { name, doing, .. } => {
                let mut runs = vec![run(name, palette::card_body(), 400)];
                if let Some(doing) = doing {
                    runs.push(run(&format!("   {doing}"), palette::dim(), 400));
                }
                line(&runs, px, rect.x + M::TAB_X, mid(rect), right, &mut frame.glyphs);
            },
        }
    }
    let hint = &layout.hint;
    let text = if menu.items.is_empty() {
        "Nothing to reopen yet: runs are kept as you quit.".to_string()
    } else {
        // What is scrolled away either side, then the keys.
        let above = (layout.first > 0).then(|| format!("{} above", layout.first));
        let below = (layout.hidden > 0).then(|| format!("+{} more", layout.hidden));
        let keys = ["↑↓ choose", "Enter reopen", "Esc close"].map(str::to_string);
        above.into_iter().chain(below).chain(keys).collect::<Vec<_>>().join("   ·   ")
    };
    line(&[run(&text, palette::dim(), 400)], small, hint.x + 8.0, mid(hint) + 2.0, hint.right() - 8.0, &mut frame.glyphs);
}

/// Append the confirm card (panel, heading, body, Cancel and Close).
pub fn draw_card(card: &ConfirmCard, layout: &CardLayout, scale: f32, cache: &mut GlyphCache, frame: &mut Frame) {
    type C = CardMetrics;
    let s = scale;
    let rounded = |rect: Rect, colour: Rgba, radius: f32| {
        RectInstance::shaped(rect.x * s, rect.y * s, rect.w * s, rect.h * s, colour, RectShape::RoundedAll, radius * s)
    };
    let panel = layout.card;
    frame.rects.push(rounded(panel, palette::card(), C::RADIUS));
    let two_buttons = !cancel_label(card.scope).is_empty();
    if two_buttons {
        frame.rects.push(rounded(layout.cancel, palette::cancel_button(), C::BUTTON_RADIUS));
    }
    frame.rects.push(rounded(layout.close, palette::close_button(), C::BUTTON_RADIUS));

    let (heading, body) = card_text(card);
    let text_w = (panel.w - 2.0 * C::PAD) * s;
    let x = ((panel.x + C::PAD) * s).round();
    let heading_y = ((panel.y + C::PAD) * s).round();
    let heading_run = [UiRun { text: heading, colour: palette::active_title(), weight: 600 }];
    layout_ui_text(cache, &heading_run, C::HEADING_PX * s, [x, heading_y], text_w, &mut frame.glyphs);
    let body_y = heading_y + line_height(C::HEADING_PX * s) + (6.0 * s).round();
    for (i, line) in body.lines().enumerate() {
        let run = [UiRun { text: line.to_string(), colour: palette::card_body(), weight: 400 }];
        let y = body_y + i as f32 * line_height(C::BODY_PX * s);
        layout_ui_text(cache, &run, C::BODY_PX * s, [x, y], text_w, &mut frame.glyphs);
    }

    if two_buttons {
        centred_label(cache, cancel_label(card.scope), palette::active_title(), layout.cancel, s, frame);
    }
    centred_label(cache, button_label(card), palette::close_button_text(), layout.close, s, frame);
}

/// A one-word button label, centred in `rect` (logical px).
fn centred_label(cache: &mut GlyphCache, text: &str, colour: Rgba, rect: Rect, s: f32, frame: &mut Frame) {
    centred_text(cache, text, colour, rect, CardMetrics::BODY_PX * s, s, frame);
}

fn centred_text(cache: &mut GlyphCache, text: &str, colour: Rgba, rect: Rect, px: f32, s: f32, frame: &mut Frame) {
    let run = [UiRun { text: text.into(), colour, weight: 500 }];
    let mut glyphs = Vec::new();
    let w = layout_ui_text(cache, &run, px, [0.0, 0.0], rect.w * s, &mut glyphs);
    let (cx, cy) = rect.centre();
    let dx = (cx * s - w / 2.0).round();
    let dy = (cy * s - line_height(px) / 2.0).round();
    frame.glyphs.extend(glyphs.into_iter().map(|mut g| {
        g.pos[0] += dx;
        g.pos[1] += dy;
        g
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::strip::{Platform, StripMetrics, layout_strip};
    use crate::render::glyphs::{SharedFonts, load_fonts};
    use std::sync::{Arc, Mutex, OnceLock};

    fn cache() -> GlyphCache {
        static FONTS: OnceLock<SharedFonts> = OnceLock::new();
        GlyphCache::with_fonts(FONTS.get_or_init(|| Arc::new(Mutex::new(load_fonts()))).clone(), 13.0, 2.0)
    }

    fn titles(n: usize) -> Vec<TabTitle> {
        (0..n).map(|i| TabTitle { program: format!("zsh{i}"), folder: "~".into() }).collect()
    }

    #[test]
    fn a_recent_tab_shows_its_age_under_its_tab_number_or_current_label() {
        use crate::chrome::tab_search::{TabFilter, TabRow, TabSearch};
        use crate::pane::PaneId;
        let mut cache = cache();
        let now = Instant::now() + Duration::from_secs(240);
        let mut menu = TabSearch::default();
        let size = winit::dpi::LogicalSize::new(320.0, 400.0);
        let rows = (1..=2).map(|id| TabRow {
            id: PaneId(id), title: "Build".into(), agent: "Codex".into(), folder: "~/api".into(),
            shared: Some(2),
            last_interaction: Some(now - Duration::from_secs(120 * id)),
        }).collect();
        menu.refresh(rows, PaneId(1), size.height);
        menu.set_scope(TabFilter::Recent, size.height);
        let layout = menu.layout(size, 232.0);
        let mut frame = Frame::default();
        let due = now + Duration::from_secs(60);
        menu.age_wake = draw_tab_search(&menu, &layout, now, &[], 2.0, &mut cache, &mut frame);
        assert_eq!(menu.age_wake, Some(due));
        assert!(!menu.take_age_wake(now));
        assert!(menu.take_age_wake(due));
        assert!(!menu.take_age_wake(due));
        for &(_, row) in &layout.rows {
            let (_, cy) = row.centre();
            let right = frame.glyphs.iter().filter(|g| g.pos[0] > (row.right() - 80.0) * 2.0);
            let ys: Vec<_> = right.map(|g| g.pos[1] / 2.0).filter(|y| *y >= row.y && *y < row.y + row.h).collect();
            assert!(ys.iter().any(|y| *y < cy) && ys.iter().any(|y| *y >= cy), "two lines at the right of {row:?}: {ys:?}");
        }
    }

    #[test]
    fn a_tabs_menu_is_a_card_with_the_pointed_line_lit_and_a_dot_a_member() {
        use crate::chrome::popup::{Kind, Popup, layout, team_lines};
        use crate::chrome::strip::Dot;
        use crate::pane::PaneId;
        let lines = team_lines(PaneId(1), &[(PaneId(2), "api".into(), Dot::Done), (PaneId(3), "web".into(), Dot::Waiting)]);
        let popup = Popup { kind: Kind::Hover(0), lines, x: 100.0, hovered: Some(2) };
        let l = layout(winit::dpi::LogicalSize::new(900.0, 600.0), &popup);
        let mut frame = Frame::default();
        draw_popup(&popup, &l, 1.0, &mut cache(), &mut frame);
        let at = |r: Rect, c: Rgba| frame.rects.iter().any(|i| i.pos == [r.x, r.y] && i.size == [r.w, r.h] && i.colour == c.0);
        assert!(at(l.panel, palette::card()));
        assert!(at(l.rows[2], palette::hover_button()) && !at(l.rows[1], palette::hover_button()));
        let dots = with_shape(&frame, RectShape::Circle);
        assert_eq!(dots.iter().filter(|d| d.colour == palette::done().0).count(), 1);
        assert_eq!(dots.iter().filter(|d| d.colour == palette::waiting().0).count(), 1);
        assert!(!frame.glyphs.is_empty());
    }

    #[test]
    fn a_team_is_a_group_in_its_own_colour_with_a_pill_on_its_lead() {
        use crate::chrome::strip::{Dot, Pills, StripExtras, TeamMark, chip_rect, chip_width};
        let t = titles(5);
        let lead = |members: Vec<Dot>, folded| TeamMark::Lead { members, folded, hue: 1 };
        let mixed = || vec![Dot::Done, Dot::Waiting, Dot::Working];
        let draw = |teams: &[TeamMark], hidden: u128, active: usize| {
            let mut pills = Pills::default();
            for (k, mark) in teams.iter().enumerate() {
                pills.push(k, chip_width(mark));
            }
            let layout = layout_strip(1360.0, 5, active, None, Platform::MacOs, StripExtras { waiting: 0, hidden, pills, ..Default::default() });
            let view = StripView { standalone: &[], titles: &t, active, hovered: None, dragging: None, icons: &[TabIcon::Prompt; 5], awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[], teams };
            let mut frame = Frame::default();
            draw_strip(&view, &layout, 1.0, &mut cache(), &mut frame);
            (frame, layout)
        };
        let coloured = |f: &Frame, c: Rgba| f.rects.iter().filter(|r| r.colour == c.0).cloned().collect::<Vec<_>>();
        let hue = palette::team(1);
        assert_ne!(palette::team(0), hue, "teams differ");
        for status in [palette::working(), palette::waiting(), palette::done(), palette::failed()] {
            assert!((0..8).all(|h| palette::team(h) != status), "a group's colour is never a status colour");
        }
        // One line in the team's colour under the lead and its members, the
        // lead being the active tab or not: drawn over the tabs.
        let calm = [TeamMark::None, lead(vec![Dot::Working, Dot::Done], false), TeamMark::Member, TeamMark::Member, TeamMark::None];
        for active in [1, 4] {
            let (frame, layout) = draw(&calm, 0, active);
            let lines: Vec<_> = coloured(&frame, hue).into_iter().filter(|r| r.size[1] == 2.0).collect();
            let (chip, _) = (chip_rect(&layout.tabs[1], &calm[1]).unwrap(), ());
            let (tab, end) = (layout.tabs[1].rect, layout.tabs[3].rect.right());
            let spans: Vec<(f32, f32)> = lines.iter().map(|l| (l.pos[0], l.pos[0] + l.size[0])).collect();
            if active == 1 {
                // The tab you are in opens onto its terminal: the line
                // stops either side of it, clear of its flared corners.
                assert_eq!(spans, [(chip.x, tab.x - StripMetrics::RADIUS), (tab.right() + StripMetrics::RADIUS, end)]);
            } else {
                assert_eq!(spans, [(chip.x, end)], "from the chip to the last member");
            }
            assert_eq!(lines[0].pos[1] + 2.0, layout.tabs[1].rect.y + layout.tabs[1].rect.h);
            let line_at = frame.rects.iter().position(|r| r.colour == hue.0 && r.size[1] == 2.0);
            assert!(line_at > frame.rects.iter().rposition(|r| r.colour == palette::active_tab().0 && r.shape == RectShape::RoundedTop as u32));
            // The pill on the lead: the team's colour, nobody needing the user.
            assert!(coloured(&frame, hue).iter().any(|r| r.pos == [chip.x, chip.y] && r.size[1] == chip.h), "the pill");
            assert!(coloured(&frame, palette::waiting()).is_empty());
        }
        // Someone needs the user: the pill turns amber (the line stays the team's).
        let needy = [TeamMark::None, lead(mixed(), false), TeamMark::Member, TeamMark::Member, TeamMark::None];
        let (frame, layout) = draw(&needy, 0, 4);
        let chip = chip_rect(&layout.tabs[1], &needy[1]).unwrap();
        assert!(coloured(&frame, palette::waiting()).iter().any(|r| r.pos == [chip.x, chip.y] && r.size == [chip.w, chip.h]));
        assert_eq!(coloured(&frame, hue).len(), 1, "only the line");
        // Folded: the line is under the lead alone, and a dot a member follows the pill.
        let (frame, layout) = draw(&[TeamMark::None, lead(mixed(), true), TeamMark::Member, TeamMark::Member, TeamMark::None], 0b01100, 4);
        let line = coloured(&frame, hue).into_iter().find(|r| r.size[1] == 2.0).unwrap();
        assert_eq!(line.pos[0] + line.size[0], layout.tabs[1].rect.right());
        assert!(line.pos[0] < layout.tabs[1].rect.x);
        let dots = with_shape(&frame, RectShape::Circle);
        for colour in [palette::done(), palette::waiting(), palette::working()] {
            assert_eq!(dots.iter().filter(|r| r.colour == colour.0).count(), 1, "{colour:?}");
        }
        // No teams, nothing in a team's colour.
        assert!((0..8).all(|h| coloured(&draw(&[], 0, 0).0, palette::team(h)).is_empty()));
    }

    /// Titles as a crowded strip has them: agents' tasks, agents by name,
    /// shells, named tabs.
    fn real_titles() -> Vec<TabTitle> {
        let t = |p: &str, f: &str| TabTitle { program: p.into(), folder: f.into() };
        vec![
            t("Agent 07", "ridge"),
            t("Fix the login redirect", "web · login-fix"),
            t("claude", "api · main"),
            t("Migrate the database", "infra"),
            t("npm run dev", "dashboard"),
            t("Agent 01 — long project title with repeated prefix", ""),
            t("WORKING ON THE MOBILE BUILD", "app"),
            t("nvim", "dotfiles"),
        ]
    }

    /// What fitting shows, ellipses and all.
    fn shown(runs: &[(String, bool)]) -> String {
        runs.iter().map(|r| r.0.as_str()).collect()
    }

    #[test]
    fn twelve_characters_of_real_titles_fit_the_room_kept_for_them() {
        let cache = cache();
        let mut widths = TitleWidths::default();
        let px = StripMetrics::TITLE_PX * 2.0;
        for n in [15, 25] {
            let l = layout_strip(1280.0, n, n / 2, None, Platform::MacOs, Default::default());
            let room = l.tabs[n / 2].title.expect("the tab you are in has a title").w;
            for title in real_titles() {
                let text = title.to_string();
                let twelve: f32 = crate::render::ui_text::grapheme_widths(&cache, &text, px, 600).iter().take(12).map(|g| g.1).sum::<f32>() / 2.0;
                assert!(twelve <= room, "n={n} {text:?}: 12 characters are {twelve} px, room {room}");
                // And drawn so: at least twelve characters of it show, or
                // its whole name (a folder goes rather than show one letter).
                // A blank the cut lands on is not drawn after the ellipsis
                // but had its room.
                let runs = label_active(&mut widths, &cache, &title, px, room * 2.0);
                let label = shown(&runs);
                let count = label.replace(crate::chrome::fit::ELLIPSIS, "").chars().count();
                let blank_at_cut = label.split_once(crate::chrome::fit::ELLIPSIS).is_some_and(|(_, end)| title.program.ends_with(&format!(" {end}")));
                assert!(count + usize::from(blank_at_cut) >= 12 || runs[0].0 == title.program, "n={n} {text:?}: {runs:?}");
            }
        }
    }

    fn agent_titles(n: usize, folder: &str) -> Vec<TabTitle> {
        (1..=n).map(|k| TabTitle { program: format!("Agent {k:02}"), folder: folder.into() }).collect()
    }

    /// Non-blank, non-ellipsis characters a label shows.
    fn seen(label: &str) -> usize {
        label.chars().filter(|c| !c.is_whitespace() && *c != '…').count()
    }

    #[test]
    fn crowded_tabs_show_what_tells_them_apart_in_the_real_font() {
        let cache = cache();
        let mut widths = TitleWidths::default();
        let px = StripMetrics::TITLE_PX * 2.0;
        let named: Vec<TabTitle> = (1..=9).map(|k| crate::procinfo::named(&format!("Agent {k:02} — long project title with repeated prefix"))).collect();
        let tasks = vec![TabTitle { program: "Fix the login redirect".into(), folder: "web".into() }, TabTitle { program: "Fix the signup page".into(), folder: "web".into() }];
        let mut with_shell = agent_titles(8, "ridge");
        with_shell.insert(3, TabTitle { program: "zsh".into(), folder: "~/x".into() });
        let mut two_folders = agent_titles(4, "ridge");
        two_folders.extend(agent_titles(4, "web"));
        // The rooms a tab you are not in has at 15 tabs in 1280 px (macOS
        // 17 px, Linux 16 px) and at 9 (35 px).
        for room in [16.0, 17.0, 35.0] {
            let mut labels = |titles: &[TabTitle]| -> Vec<String> {
                let refs: Vec<&TabTitle> = titles.iter().collect();
                label_others_in(&mut widths, &cache, &refs, px, room * 2.0).iter().map(|r| shown(r)).collect()
            };
            let agents = labels(&agent_titles(17, "ridge"));
            assert_eq!((agents[6].as_str(), agents[16].as_str()), ("07", "17"), "room {room}");
            assert_eq!(labels(&named)[0], "01", "room {room}");
            let shells = labels(&with_shell);
            assert_eq!(shells.iter().enumerate().filter(|&(k, _)| k != 3).map(|(_, l)| l.as_str()).collect::<Vec<_>>(), ["01", "02", "03", "04", "05", "06", "07", "08"], "room {room}: one shell changes nothing");
            for scene in [&tasks, &two_folders, &real_titles(), &with_shell] {
                let shown = labels(scene);
                for (k, label) in shown.iter().enumerate() {
                    // Never a lone letter and an ellipsis, nor an ellipsis alone.
                    assert!(label.is_empty() || seen(label) >= 2 || seen(label) == seen(&scene[k].to_string()), "room {room}: {label:?}");
                    for (j, other) in shown.iter().enumerate().skip(k + 1) {
                        if scene[j] != scene[k] && seen(label) >= 2 && seen(other) >= 2 {
                            assert_ne!(label, other, "room {room}: {} and {}", scene[k], scene[j]);
                        }
                    }
                }
            }
        }
        // The tab you are in, short of room: its start and its end.
        // The minimum width for Ag…07 depends on the system font.
        // Exercise the same tight cut even with a full-em ellipsis.
        let title = &agent_titles(7, "ridge")[6];
        let measured = widths.measure(&cache, title, px, 600);
        let tight = [0, 1, 6, 7].into_iter().map(|i| measured.graphemes[i].1).sum::<f32>()
            + measured.ellipsis_w + cut_slack(px);
        let here = shown(&label_active(&mut widths, &cache, title, px, (40.0_f32 * 2.0).max(tight.ceil())));
        assert!(here.starts_with('A') && here.ends_with("07") && here.contains('…'), "{here:?}");
        let roomy = label_active(&mut widths, &cache, &agent_titles(7, "ridge")[6], px, 300.0 * 2.0);
        assert_eq!(roomy, [("Agent 07".to_string(), false), (" — ridge".to_string(), true)]);
    }

    #[test]
    fn measured_titles_are_remembered_but_not_for_ever() {
        let cache = cache();
        let px = StripMetrics::TITLE_PX * 2.0;
        let mut widths = TitleWidths::default();
        let t = TabTitle { program: "Agent 07".into(), folder: "ridge".into() };
        let first = widths.measure(&cache, &t, px, 400);
        let again = widths.measure(&cache, &t, px, 400);
        assert!(std::rc::Rc::ptr_eq(&first, &again), "measured once");
        assert_eq!(widths.len(), 1);
        widths.measure(&cache, &t, px, 600);
        assert_eq!(widths.len(), 2, "each weight its own");
        for k in 0..2 * TitleWidths::MAX {
            widths.measure(&cache, &TabTitle { program: format!("Agent {k}"), folder: String::new() }, px, 400);
            assert!(widths.len() <= TitleWidths::MAX);
        }
    }

    #[test]
    fn a_tabs_label_does_not_depend_on_which_tab_you_are_in_and_tells_it_apart() {
        use crate::chrome::strip::StripExtras;
        let cache = cache();
        let mut widths = TitleWidths::default();
        for n in [9, 15] {
            // Agents in two folders, and a shell among them.
            let mut t = agent_titles(n / 2, "ridge");
            t.extend(agent_titles(n - 1 - n / 2, "web"));
            t.insert(3, TabTitle { program: "zsh".into(), folder: "~/x".into() });
            let icons = vec![TabIcon::Prompt; n];
            let mut labels = |active: usize, hidden: u128| {
                let layout = layout_strip(1280.0, n, active, None, Platform::MacOs, StripExtras { hidden, ..Default::default() });
                let view = StripView { standalone: &[], titles: &t, active, hovered: None, dragging: None, icons: &icons, awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[], teams: &[] };
                tab_labels(&view, &layout, 2.0, &cache, &mut widths).iter().map(|r| shown(r)).collect::<Vec<_>>()
            };
            let by_agent = labels(0, 0);
            let by_shell = labels(3, 0);
            let by_last = labels(n - 1, 0);
            for k in 1..n - 1 {
                if k != 3 {
                    assert_eq!(by_agent[k], by_shell[k], "n={n} tab {k}");
                    assert_eq!(by_agent[k], by_last[k], "n={n} tab {k}");
                }
            }
            for (k, label) in by_agent.iter().enumerate().skip(1) {
                for (j, other) in by_agent.iter().enumerate().skip(k + 1) {
                    if seen(label) >= 2 && seen(other) >= 2 {
                        assert_ne!(label, other, "n={n}: {} and {}", t[k], t[j]);
                    }
                }
            }
            // A tab folded away has no label.
            assert!(labels(0, 1 << 5)[5].is_empty());
        }
        // Agents numbered apart across two folders, and a shell: each by
        // its number, whichever tab you are in.
        for n in [9, 15] {
            let mut t: Vec<TabTitle> = (1..n).map(|k| TabTitle { program: format!("Agent {k:02}"), folder: if k <= n / 2 { "ridge" } else { "web" }.into() }).collect();
            t.insert(3, TabTitle { program: "zsh".into(), folder: "~/x".into() });
            let icons = vec![TabIcon::Prompt; n];
            for active in [0, 3, n - 1] {
                let layout = layout_strip(1280.0, n, active, None, Platform::MacOs, Default::default());
                let view = StripView { standalone: &[], titles: &t, active, hovered: None, dragging: None, icons: &icons, awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[], teams: &[] };
                let shown: Vec<String> = tab_labels(&view, &layout, 2.0, &cache, &mut widths).iter().map(|r| shown(r)).collect();
                for (k, title) in t.iter().enumerate().filter(|&(k, _)| k != active && k != 3) {
                    assert_eq!(shown[k], title.program["Agent ".len()..], "n={n} active={active}");
                }
            }
        }
    }

    #[test]
    fn crowded_tabs_are_drawn_where_they_are_hit() {
        use crate::chrome::strip::{Dot, Pills, StripExtras, TeamMark, chip_width, hit_test};
        let n = 18;
        let mut teams = vec![TeamMark::None; n];
        teams[3] = TeamMark::Lead { members: vec![Dot::Done, Dot::Waiting], folded: false, hue: 0 };
        teams[4] = TeamMark::Member;
        teams[5] = TeamMark::Member;
        let mut pills = Pills::default();
        pills.push(3, chip_width(&teams[3]));
        let t = titles(n);
        let active = 5;
        for hovered in [2, 9] {
            let layout = layout_strip(1280.0, n, active, Some(hovered), Platform::MacOs, StripExtras { pills, ..Default::default() });
            let view = StripView { standalone: &[], titles: &t, active, hovered: Some(StripHit::Tab(hovered)), dragging: None, icons: &vec![TabIcon::Prompt; n], awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[], teams: &teams };
            let mut frame = Frame::default();
            draw_strip(&view, &layout, 2.0, &mut cache(), &mut frame);
            let body = |colour: Rgba| {
                let r = frame.rects.iter().find(|r| r.colour == colour.0 && r.shape == RectShape::RoundedTop as u32).expect("drawn");
                Rect { x: r.pos[0] / 2.0, y: r.pos[1] / 2.0, w: r.size[0] / 2.0, h: r.size[1] / 2.0 }
            };
            // The wide tab you are in, and the one under the pointer, are
            // drawn just where they are hit.
            let here = body(palette::active_tab());
            assert_eq!((here.x, here.w), (layout.tabs[active].rect.x, layout.tabs[active].rect.w));
            assert!(here.w > layout.tabs[0].rect.w);
            let lit = body(palette::hover_tab());
            assert_eq!(lit, layout.tabs[hovered].rect);
            for (rect, i) in [(here, active), (lit, hovered)] {
                let y = rect.y + rect.h / 2.0;
                assert_eq!(hit_test(&layout, rect.x + 1.0, y), StripHit::Tab(i));
                assert_ne!(hit_test(&layout, rect.x - 1.0, y), StripHit::Tab(i));
                assert_ne!(hit_test(&layout, rect.right() + 1.0, y), StripHit::Tab(i));
            }
        }
    }

    #[test]
    fn a_tooltip_is_a_card_inside_the_window_with_a_line_a_line() {
        let window = winit::dpi::LogicalSize::new(600.0, 300.0);
        let anchor = Rect { x: 560.0, y: 14.0, w: 33.0, h: 28.0 };
        let mut one = Frame::default();
        let r1 = draw_tip("3 agents need you — ⌘J goes to the next", anchor, window, 2.0, &mut cache(), &mut one);
        let mut two = Frame::default();
        let r2 = draw_tip("Agent 07 — ridge\n~/code/ridge", anchor, window, 2.0, &mut cache(), &mut two);
        for (r, frame) in [(r1, &one), (r2, &two)] {
            assert!(r.x >= 0.0 && r.right() <= 600.0 && r.y >= StripMetrics::HEIGHT, "{r:?}");
            assert!(frame.rects.iter().any(|i| i.pos == [r.x * 2.0, r.y * 2.0] && i.size == [r.w * 2.0, r.h * 2.0] && i.colour == palette::card().0));
            assert!(!frame.glyphs.is_empty());
            // Every glyph inside the card.
            assert!(frame.glyphs.iter().all(|g| g.pos[0] >= r.x * 2.0 && g.pos[0] + g.size[0] <= r.right() * 2.0 + 1.0), "{r:?}");
        }
        assert_eq!(r2.h - r1.h, crate::chrome::tip::TipMetrics::LINE_H, "a line a line");
        // Lines are 34 physical px apart; a line's glyphs centre within a few px.
        let lines = |f: &Frame| { let mut ys: Vec<i64> = f.glyphs.iter().map(|g| (g.pos[1] + g.size[1] / 2.0) as i64).collect(); ys.sort(); ys.dedup_by(|a, b| (*a - *b).abs() < 17); ys.len() };
        assert_eq!((lines(&one), lines(&two)), (1, 2));
    }

    fn draw(n: usize, active: usize, hovered: Option<StripHit>) -> (Frame, StripLayout) {
        draw_icons(&vec![TabIcon::Prompt; n], active, hovered)
    }

    fn draw_icons(icons: &[TabIcon], active: usize, hovered: Option<StripHit>) -> (Frame, StripLayout) {
        let n = icons.len();
        let hovered_tab = match hovered {
            Some(StripHit::Tab(i) | StripHit::Close(i)) => Some(i),
            _ => None,
        };
        let layout = layout_strip(1360.0, n, active, hovered_tab, Platform::MacOs, Default::default());
        let t = titles(n);
        let view = StripView { standalone: &[], titles: &t, active, hovered, dragging: None, icons, awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[], teams: &[] };
        let mut frame = Frame::default();
        draw_strip(&view, &layout, 2.0, &mut cache(), &mut frame);
        (frame, layout)
    }

    fn draw_extras(awake: AwakeIcon, waiting: usize) -> (Frame, StripLayout) {
        draw_pill(awake, waiting, None, false, 1360.0, 2.0)
    }

    fn draw_pill(awake: AwakeIcon, waiting: usize, hovered: Option<StripHit>, open: bool, width: f32, scale: f32) -> (Frame, StripLayout) {
        use crate::chrome::strip::StripExtras;
        let layout = layout_strip(width, 1, 0, None, Platform::MacOs, StripExtras { waiting, ..Default::default() });
        let t = titles(1);
        let view = StripView { standalone: &[], titles: &t, active: 0, hovered, dragging: None, icons: &[TabIcon::Prompt], awake, native_spinners: false, needs_you_open: open, context: &[], teams: &[] };
        let mut frame = Frame::default();
        let mut glyphs = cache();
        glyphs.set_scale(scale);
        draw_strip(&view, &layout, scale, &mut glyphs, &mut frame);
        (frame, layout)
    }

    #[test]
    fn pill_inbox_stays_selected_when_the_pointer_leaves() {
        let selected = |hover, open| {
            let (frame, layout) = draw_pill(AwakeIcon::Holding, 1, hover, open, 1360.0, 2.0);
            frame.rects.iter().any(|r| r.pos[0] == layout.count.x * 2.0 && r.colour == palette::row_selected().0)
        };
        assert!(!selected(Some(StripHit::NeedsYou), false));
        assert!(selected(Some(StripHit::NeedsYou), true));
        assert!(selected(None, true));
    }

    fn awake_glyph(f: &Frame, layout: &StripLayout) -> GlyphInstance {
        let (cx, cy) = layout.awake.centre();
        let pos = [((cx - 8.0) * 2.0).round(), ((cy - 8.0) * 2.0).round()];
        *f.glyphs.iter().find(|g| g.pos == pos).expect("awake glyph")
    }

    #[test]
    fn extras_share_one_pill() {
        let (f, layout) = draw_extras(AwakeIcon::Off, 0);
        let pills: Vec<_> = with_shape(&f, RectShape::RoundedAll).into_iter().filter(|r| r.colour == palette::pill_edge().0).collect();
        assert_eq!(pills.len(), 1);
        let count = layout.count;
        assert_eq!(pills[0].pos[0], layout.awake.x * 2.0);
        assert_eq!(pills[0].pos[0] + pills[0].size[0], count.right() * 2.0);
        let dividers = f.rects.iter().filter(|r| r.colour == palette::pill_edge().0 && r.pos[0] == count.x * 2.0 && r.size[0] == 1.0).count();
        assert_eq!(dividers, 1, "a hairline between the cup and the count");
    }

    #[test]
    fn linux_window_buttons_are_round_and_always_visible() {
        let layout = layout_strip(900.0, 2, 0, None, Platform::Linux, Default::default());
        let t = titles(2);
        let view = StripView { standalone: &[], titles: &t, active: 0, hovered: None, dragging: None, icons: &[TabIcon::Prompt; 2], awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[], teams: &[] };
        let mut frame = Frame::default();
        draw_strip(&view, &layout, 1.0, &mut cache(), &mut frame);
        let rounds = with_shape(&frame, RectShape::Circle).into_iter().filter(|r| r.colour == palette::window_button().0).count();
        assert_eq!(rounds, 3, "one resting background each, GNOME-style");
        // Hovering lifts just that one.
        let hover = StripView { hovered: Some(StripHit::WindowButton(WindowButton::Close)), ..view };
        let mut frame = Frame::default();
        draw_strip(&hover, &layout, 1.0, &mut cache(), &mut frame);
        let rounds = |c: Rgba| with_shape(&frame, RectShape::Circle).into_iter().filter(|r| r.colour == c.0).count();
        assert_eq!((rounds(palette::window_button()), rounds(palette::hover_button())), (2, 1));
    }

    #[test]
    fn a_permission_row_draws_allow_and_deny() {
        use crate::chrome::needs_you::{NeedsYouMenu, dropdown_layout, list_items};
        let mut row = agent_row(1, crate::agent::status::Status::Waiting);
        row.answerable = true;
        row.always = Some("Edit(src/**)".into());
        let items = list_items(&[row]);
        let layout = dropdown_layout(winit::dpi::LogicalSize::new(900.0, 600.0), 880.0, &items);
        let menu = NeedsYouMenu::new(items);
        let frame = needs_you_frame(&menu, &layout, 1.0);
        let answer = layout.buttons.iter().flatten().next().expect("has buttons");
        let at = |rect: Rect, colour: Rgba| frame.rects.iter().any(|r| r.pos == [rect.x, rect.y] && r.colour == colour.0);
        assert!(at(answer.allow, palette::close_button()), "Allow, the blue one");
        assert!(at(answer.deny, palette::deny_button()), "Deny");
        assert!(at(answer.always.expect("offered"), palette::deny_button()), "Always allow");
        assert_ne!(palette::deny_button().0, palette::hover_button().0, "visible on a selected row");
    }

    #[test]
    fn review_in_tab_is_a_visible_action_that_opens_the_request() {
        use crate::chrome::needs_you::{ListHit, NeedsYouMenu, dropdown_layout, list_hit, list_items};
        let mut row = agent_row(1, crate::agent::status::Status::Waiting);
        row.answerable = true;
        row.policy = crate::agent::status::AnswerPolicy::ReviewInTab;
        let pane = row.pane;
        let items = list_items(&[row]);
        let layout = dropdown_layout(winit::dpi::LogicalSize::new(900.0, 600.0), 880.0, &items);
        let review = layout.buttons.iter().flatten().next().unwrap().allow;
        let (x, y) = review.centre();
        assert_eq!(list_hit(&layout, &items, x, y), Some(ListHit::Jump(pane)));
        let frame = needs_you_frame(&NeedsYouMenu::new(items), &layout, 1.0);
        assert!(frame.glyphs.iter().any(|g| review.contains(g.pos[0], g.pos[1]) && g.colour == palette::active_title().0),
            "Review in tab should look enabled even when inline approval is unavailable");
    }

    #[test]
    fn a_questions_choices_are_drawn_as_buttons() {
        use crate::chrome::needs_you::{NeedsYouMenu, dropdown_layout};
        let mut row = agent_row(1, crate::agent::status::Status::Waiting);
        row.ask = Some("Which one?".into());
        row.choices = vec!["Red".into(), "Blue".into()];
        let items = crate::chrome::needs_you::list_items(&[row]);
        let layout = dropdown_layout(winit::dpi::LogicalSize::new(900.0, 600.0), 880.0, &items);
        let menu = NeedsYouMenu::new(items);
        let frame = needs_you_frame(&menu, &layout, 1.0);
        let choices = layout.choices.iter().find(|c| !c.is_empty()).expect("has choices");
        assert_eq!(choices.len(), 3);
        for rect in choices {
            assert!(frame.rects.iter().any(|r| r.pos == [rect.x, rect.y] && r.colour == palette::deny_button().0), "{rect:?}");
        }
    }

    #[test]
    fn pinned_awake_draws_a_filled_pill() {
        let pills = |f: &Frame| with_shape(f, RectShape::RoundedAll).into_iter().filter(|r| r.colour == palette::hover_button().0).count();
        let (off, layout) = draw_extras(AwakeIcon::Off, 0);
        assert_eq!(awake_glyph(&off, &layout).colour, palette::title().0);
        let (holding, layout) = draw_extras(AwakeIcon::Holding, 0);
        assert_eq!(awake_glyph(&holding, &layout).colour, palette::working().0);
        assert_eq!(pills(&holding), pills(&off));
        let (pinned, layout) = draw_extras(AwakeIcon::Pinned, 0);
        // Pinned: the whole button is blue, the cup dark on it.
        let blue = with_shape(&pinned, RectShape::RoundedAll).into_iter().filter(|r| r.colour == palette::working().0).count();
        assert_eq!(blue, 1);
        assert_eq!(pills(&pinned), pills(&off));
        assert_eq!(awake_glyph(&pinned, &layout).colour, palette::strip().0);
    }

    #[test]
    fn pill_inbox_and_count_fit_even_at_99_plus() {
        for width in [320.0, 1360.0] {
            for scale in [1.0, 1.5, 2.0] {
                for n in [0, 1, 8, 10, 88, 100, usize::MAX] {
                    let (f, layout) = draw_pill(AwakeIcon::Off, n, None, false, width, scale);
                    let count = layout.count;
                    let compact = width == 320.0;
                    assert_eq!(count.w < StripMetrics::INBOX_W, compact);
                    let glyphs: Vec<_> = f.glyphs.iter().filter(|g| g.pos[0] >= count.x * scale).collect();
                    let icons = usize::from(!compact || n < 100);
                    assert_eq!(glyphs.len(), icons + crate::chrome::strip::count_label(n).len(), "full count {n}");
                    let badge = with_shape(&f, RectShape::RoundedAll).into_iter()
                        .find(|r| r.pos[0] > count.x * scale).expect("count badge");
                    assert_eq!(badge.colour == palette::waiting().0, n > 0);
                    assert!(badge.pos[0] + badge.size[0] <= (count.right() - 3.0) * scale);
                    if icons > 0 {
                        assert!(glyphs[0].pos[0] + glyphs[0].size[0] + 2.0 * scale <= badge.pos[0]);
                    }
                    for g in &glyphs[icons..] {
                        for axis in 0..2 {
                            assert!(g.pos[axis] >= badge.pos[axis] + scale);
                            assert!(g.pos[axis] + g.size[axis] <= badge.pos[axis] + badge.size[axis] - scale);
                        }
                    }
                }
            }
        }
    }

    fn draw_native(dragging: Option<(usize, f32)>) -> (Frame, StripLayout, Vec<Rect>) {
        let layout = layout_strip(1360.0, 2, 0, None, Platform::MacOs, Default::default());
        let t = titles(2);
        let icons = [TabIcon::Prompt, working("codex", 0)];
        let view = StripView { standalone: &[], titles: &t, active: 0, hovered: None, dragging, icons: &icons, awake: AwakeIcon::Off, native_spinners: true, needs_you_open: false, context: &[], teams: &[] };
        let mut frame = Frame::default();
        let spots = draw_strip(&view, &layout, 2.0, &mut cache(), &mut frame);
        (frame, layout, spots)
    }

    #[test]
    fn native_spinner_reports_only_the_ring_and_keeps_the_agent_in_the_tab() {
        for dragging in [None, Some((1, 700.0))] {
            let (f, layout, spots) = draw_native(dragging);
            let slot = layout.tabs[1].icon.unwrap();
            let dx = dragging.map_or(0.0, |(_, x)| x - layout.tabs[1].rect.x);
            let at = Rect { x: slot.x + dx, ..slot };
            assert_eq!(spots.len(), 1);
            assert_eq!(spots[0].centre(), at.centre());
            let icons = glyphs_at(&f, at, 2.0);
            assert_eq!(icons.len(), 1, "the compositor should animate only the ring");
            assert_ne!(icons[0].colour, palette::working().0);
            assert!(icons[0].size[0] + 8.0 <= spots[0].w * 2.0);
        }
    }

    /// The needs-you list drawn, its panel and its scrolled body as one frame.
    fn needs_you_frame(menu: &NeedsYouMenu, layout: &DropdownLayout, scale: f32) -> Frame {
        let (mut panel, mut body) = (Frame::default(), Frame::default());
        draw_needs_you(menu, layout, std::time::Instant::now(), scale, &mut cache(), &mut panel, &mut body);
        panel.rects.extend(body.rects);
        panel.glyphs.extend(body.glyphs);
        panel
    }

    #[test]
    fn a_scrolled_list_draws_its_cards_clipped_to_the_list() {
        use crate::chrome::needs_you::{NeedsYouMenu, list_items};
        let rows: Vec<_> = (1..=12).map(|i| agent_row(i, crate::agent::status::Status::Waiting)).collect();
        let size = winit::dpi::LogicalSize::new(1200.0, 400.0);
        let mut menu = NeedsYouMenu::new(list_items(&rows));
        menu.scroll(37.0, size, 1190.0);
        let layout = menu.layout(size, 1190.0);
        let (mut panel, mut body) = (Frame::default(), Frame::default());
        draw_needs_you(&menu, &layout, std::time::Instant::now(), 2.0, &mut cache(), &mut panel, &mut body);
        let v = layout.viewport;
        assert_eq!(body.clip, Some([v.x * 2.0, v.y * 2.0, v.w * 2.0, v.h * 2.0]), "the cards, cut to the list");
        assert_eq!(panel.clip, None);
        // The panel, and the lines above and under the list, are not cut.
        assert!(panel.rects.iter().any(|r| r.pos == [layout.panel.x * 2.0, layout.panel.y * 2.0] && r.colour == palette::active_tab().0));
        for line in [layout.above.expect("scrolled"), layout.footer.expect("more below")] {
            assert!(panel.glyphs.iter().any(|g| g.pos[1] >= (line.y - 2.0) * 2.0 && g.pos[1] <= (line.y + line.h) * 2.0), "{line:?}");
        }
        // Every card is in the clipped layer, the first one cut by the list's top.
        let first = layout.items[0];
        assert!(first.y < v.y, "{first:?} {v:?}");
        assert!(body.rects.iter().any(|r| r.pos == [first.x * 2.0, first.y * 2.0]));
    }

    fn menu_frame(rows: &[crate::agent::board::AgentRow], select: i32) -> (Frame, DropdownLayout) {
        use crate::chrome::needs_you::{dropdown_layout, list_items};
        let mut menu = NeedsYouMenu::new(list_items(rows));
        menu.move_selection(select);
        let layout = dropdown_layout(winit::dpi::LogicalSize::new(1200.0, 800.0), 1190.0, &menu.items);
        let frame = needs_you_frame(&menu, &layout, 2.0);
        (frame, layout)
    }

    fn agent_row(pane: u64, status: crate::agent::status::Status) -> crate::agent::board::AgentRow {
        crate::agent::board::AgentRow {
            pane: crate::pane::PaneId(pane),
            window: winit::window::WindowId::from(1),
            title: "claude — api".into(),
            task: Some("Fix login".into()),
            status,
            provider: None,
            request: None,
            lines: None,
            source: Default::default(),
            waiting_since: Some(std::time::Instant::now()),
            ask: Some("Allow edit?".into()),
            answerable: false,
            detail: None,
            always: None,
            hour: false,
            choices: Vec::new(),
            policy: Default::default(), ticked: None,
            mark: Default::default(),
            usage: None,
            usage_high: false,
            granted: None,
            team: None,
        }
    }

    #[test]
    fn needs_you_draws_panel_selection_and_dots() {
        use crate::agent::status::Status;
        let rows = [agent_row(1, Status::Waiting), agent_row(2, Status::Waiting), agent_row(3, Status::Working)];
        let (f, layout) = menu_frame(&rows, 1);
        let panels: Vec<_> = with_shape(&f, RectShape::RoundedAll).into_iter().filter(|r| r.colour == palette::active_tab().0).collect();
        assert_eq!(panels.len(), 1);
        assert_eq!((panels[0].pos, panels[0].size), ([layout.panel.x * 2.0, layout.panel.y * 2.0], [layout.panel.w * 2.0, layout.panel.h * 2.0]));
        // The second waiting row (item 2) is selected.
        let picked: Vec<_> = with_shape(&f, RectShape::RoundedAll).into_iter().filter(|r| r.colour == palette::row_selected().0).collect();
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].pos[1], layout.items[2].y * 2.0);
        // The others have cards too, unlit.
        assert_eq!(with_shape(&f, RectShape::RoundedAll).into_iter().filter(|r| r.colour == palette::row().0).count(), 2);
        let dots = |c: Rgba| with_shape(&f, RectShape::Circle).into_iter().filter(|r| r.colour == c.0).count();
        assert_eq!((dots(palette::waiting()), dots(palette::working())), (2, 1));
        assert!(f.glyphs.len() > 40, "headers, titles, tasks and asks are text");
    }

    #[test]
    fn the_take_back_hint_is_never_cut_off_by_a_long_grant() {
        use crate::agent::status::Status;
        use crate::chrome::needs_you::{list_items, row_parts};
        type L = ListMetrics;
        // At work (one line), or asking (the grant on the line under it).
        let mut asking = agent_row(1, Status::Waiting);
        asking.answerable = true;
        for row in [agent_row(1, Status::Working), asking] {
            // The last glyphs drawn on the grant's line, for a grant far
            // too long to fit.
            let tail = |fill: char| {
                let mut row = row.clone();
                let label = fill.to_string().repeat(400);
                row.granted = Some(crate::agent::grants::Held { rule: "r".into(), label, left: std::time::Duration::from_secs(60) });
                let k = list_items(std::slice::from_ref(&row)).iter().position(|i| matches!(i, ListItem::Row(_))).unwrap();
                let (f, layout) = menu_frame(&[row.clone()], 0);
                let card = layout.items[k];
                let parts = row_parts(card, &row);
                let (top, bottom) = match parts.byline_cy {
                    Some(cy) => (cy - L::BYLINE_H / 2.0, cy + L::BYLINE_H / 2.0),
                    None => (card.y, card.y + card.h),
                };
                let mut on_line: Vec<GlyphInstance> = f.glyphs.iter().copied().filter(|g| g.pos[1] >= top * 2.0 && g.pos[1] < bottom * 2.0).collect();
                on_line.sort_by(|a, b| a.pos[0].total_cmp(&b.pos[0]));
                on_line.iter().rev().take(8).map(|g| (g.pos, g.uv_pos)).collect::<Vec<_>>()
            };
            let (a, b) = (tail('a'), tail('b'));
            assert_eq!(a.len(), 8);
            assert_eq!(a, b, "the line ends with the hint, whatever the grant says");
        }
    }

    #[test]
    fn empty_needs_you_says_so() {
        let (f, _) = menu_frame(&[], 0);
        let labels = format!("{EMPTY_TEXT} All New & updated 0");
        assert_eq!(f.glyphs.len(), labels.chars().filter(|c| !c.is_whitespace()).count());
    }

    /// The glyph drawn at tab `i`'s icon slot.
    fn icon_glyph(f: &Frame, layout: &StripLayout, i: usize) -> GlyphInstance {
        let at = layout.tabs[i].icon.expect("icon slot");
        *f.glyphs.iter().find(|g| g.pos == [(at.x * 2.0).round(), (at.y * 2.0).round()]).expect("glyph at icon slot")
    }

    #[test]
    fn status_marks_leave_agent_icons_in_place() {
        use crate::agent::status::{Mark, Status};
        for (mark, colour) in [(Mark::Done, palette::done()), (Mark::Asking, palette::waiting()), (Mark::Failed, palette::failed())] {
            let marked = |agent| tab_icon(Status::Waiting, mark, Some(agent), 0);
            let icons = [TabIcon::Agent(Icon::Claude), marked("claude"), marked("codex"), TabIcon::Agent(Icon::Codex)];
            let (frame, layout) = draw_icons(&icons, 1, Some(StripHit::Tab(2)));
            assert_ne!(icons[1], icons[2], "the same status must not hide the provider");
            let glows = with_shape(&frame, RectShape::TabGlow);
            assert_eq!(glows.len(), 2, "only the marked tabs glow");
            for (rest, marked) in [(0, 1), (3, 2)] {
                let glow = glows[marked - 1];
                let tab = layout.tabs[marked].rect;
                assert_eq!(glow.pos, [tab.x * 2.0, tab.y * 2.0]);
                assert_eq!(glow.size, [tab.w * 2.0, tab.h * 2.0]);
                assert_eq!(glow.colour[..3], colour.0[..3]);
                assert!(glow.colour[3] > 0.0 && glow.colour[3] < 0.5);
                let (original, shown) = (icon_glyph(&frame, &layout, rest), icon_glyph(&frame, &layout, marked));
                assert_eq!((shown.uv_pos, shown.size), (original.uv_pos, original.size));
                let (x, y) = layout.tabs[marked].icon.unwrap().centre();
                let dot = with_shape(&frame, RectShape::Circle).into_iter().find(|r| {
                    r.colour == colour.0 && r.pos[0] > x * 2.0 && r.pos[0] < (x + 9.0) * 2.0
                }).expect("status badge at the bottom right");
                assert!(dot.pos[1] > y * 2.0 && dot.size[0] < WAITING_DOT * 2.0);
                assert!(dot.pos[0] + dot.size[0] < layout.tabs[marked].title.unwrap().x * 2.0);
            }
        }
    }

    fn marked_claude(mark: Mark) -> TabIcon {
        TabIcon::Marked { glyph: Some(Icon::Claude), mark, glow: GLOW_STEPS }
    }

    #[test]
    fn crowded_status_badges_stay_inside_their_tabs_and_follow_a_drag() {
        use crate::chrome::strip::StripExtras;
        let titles = titles(25);
        let icons = vec![marked_claude(Mark::Done); titles.len()];
        let layout = layout_strip(640.0, titles.len(), 0, None, Platform::MacOs, StripExtras { hidden: 2, ..Default::default() });
        let view = StripView { standalone: &[], titles: &titles, active: 0, hovered: None, dragging: Some((3, 305.0)), icons: &icons, awake: AwakeIcon::Off, native_spinners: true, needs_you_open: false, context: &[], teams: &[] };
        let mut cache = cache();
        for scale in [1.0, 1.5, 2.0] {
            cache.set_scale(scale);
            let (mut strip, mut lifted) = (Frame::default(), Frame::default());
            let rings = draw_strip_layers(&view, &layout, scale, &mut cache, &mut TitleWidths::default(), &mut strip, &mut lifted);
            assert!(rings.is_empty());
            let shown = layout.tabs.iter().filter(|t| t.rect.w > 0.0).count();
            assert!(shown > 3 && shown < titles.len() - 1);
            for (frame, count) in [(&strip, shown - 1), (&lifted, 1)] {
                let glows = with_shape(frame, RectShape::TabGlow);
                let dots: Vec<_> = with_shape(frame, RectShape::Circle).into_iter().filter(|r| r.colour == palette::done().0).collect();
                assert_eq!((glows.len(), dots.len()), (count, count));
                for (glow, dot) in glows.into_iter().zip(dots) {
                    assert!(dot.pos[0] >= glow.pos[0] && dot.pos[0] + dot.size[0] <= glow.pos[0] + glow.size[0]);
                    assert!(dot.pos[1] + dot.size[1] < glow.pos[1] + glow.size[1]);
                    let icon_right = if glow.size[0] >= StripMetrics::HIDE_TITLE_BELOW * scale {
                        glow.pos[0] + (StripMetrics::TAB_PAD_L + StripMetrics::ICON) * scale
                    } else {
                        glow.pos[0] + (glow.size[0] + StripMetrics::ICON * scale) / 2.0
                    };
                    assert_eq!(dot.pos[0] + dot.size[0] / 2.0, icon_right);
                }
            }
            assert_eq!(with_shape(&lifted, RectShape::TabGlow)[0].pos[0], 305.0 * scale);
        }
    }

    #[test]
    fn completion_glow_fades_by_three_seconds_leaving_the_badge_and_icon() {
        use crate::agent::hooks::HookSignal;
        let t = Instant::now();
        let mut pane = PaneStatus::default();
        pane.set_agent(Some("codex".into()));
        pane.on_hook(t, HookSignal::Finished);
        let at = |ms| t + Duration::from_millis(ms);
        let render = |ms, active| {
            let icon = pane_icon(&pane, at(ms), 0).0;
            let (frame, layout) = draw_icons(&[icon, TabIcon::Prompt], active, None);
            let level = with_shape(&frame, RectShape::TabGlow).first().map_or(0.0, |r| r.colour[3]);
            let dot = *with_shape(&frame, RectShape::Circle).into_iter().find(|r| r.colour == palette::done().0).unwrap();
            (level, dot, icon_glyph(&frame, &layout, 0).uv_pos)
        };
        let (full, badge, glyph) = render(0, 0);
        assert!(full > 0.0);
        assert_eq!(render(2500, 1), (full, badge, glyph));
        let mid = render(2850, 0).0;
        assert!(mid > 0.0 && mid < full);
        assert_eq!(render(3000, 1), (0.0, badge, glyph));
        assert_eq!(render(60000, 0), (0.0, badge, glyph));
        // No continuous animation while holding the glow, or once it has faded.
        let mut now = t;
        let mut wakes = 0;
        while let (_, Some(next)) = pane_icon(&pane, now, 0) {
            assert!(next > now && next >= at(2700) && next <= at(3000));
            wakes += 1;
            assert!(wakes <= 12);
            now = next;
        }
        assert_eq!(now, at(3000));
    }

    #[test]
    fn completion_glow_starts_at_the_result_and_ignores_reminders() {
        use crate::agent::hooks::HookSignal;
        let t = Instant::now();
        let at = |sec| t + Duration::from_secs(sec);
        let mut pane = PaneStatus::default();
        pane.set_agent(Some("claude".into()));
        for signal in [HookSignal::Failed("error".into()), HookSignal::Waiting("which?".into())] {
            pane.on_hook(t, signal);
            let (icon, wake) = pane_icon(&pane, at(60), 0);
            assert_eq!(wake, None);
            assert_eq!(with_shape(&draw_icons(&[icon], 0, None).0, RectShape::TabGlow).len(), 1);
        }
        pane.on_hook(at(61), HookSignal::Finished);
        let fresh = pane_icon(&pane, at(61), 0);
        assert!(fresh.1.is_some(), "a long wait cannot use up the glow");
        pane.on_hook(at(62), HookSignal::Finished);
        assert_eq!(pane_icon(&pane, at(62), 0), fresh);
        pane.on_hook(at(70), HookSignal::IdleReminder("idle".into()));
        assert_eq!(pane_icon(&pane, at(70), 0).1, None);
        pane.on_hook(at(71), HookSignal::Working);
        pane.on_hook(at(72), HookSignal::Finished);
        assert!(pane_icon(&pane, at(72), 0).1.is_some());
        pane.on_key();
        assert_eq!(pane_icon(&pane, at(73), 0), (TabIcon::Agent(Icon::Claude), None));
    }

    #[test]
    fn a_finished_tab_draws_a_green_dot() {
        use crate::agent::status::Status;
        assert_eq!(tab_icon(Status::Waiting, crate::agent::status::Mark::Done, Some("claude"), 3), marked_claude(Mark::Done));
        assert_eq!(tab_icon(Status::Working, crate::agent::status::Mark::Done, Some("claude"), 3), TabIcon::Working { glyph: Some(Icon::Claude), frame: 3 }, "only while it waits");
        let (f, _) = draw_icons(&[TabIcon::Prompt, marked_claude(Mark::Done), marked_claude(Mark::Asking)], 0, None);
        let dots = |c: Rgba| with_shape(&f, RectShape::Circle).into_iter().filter(|r| r.colour == c.0).count();
        assert_eq!((dots(palette::done()), dots(palette::waiting())), (1, 1));
        assert_ne!(palette::done().0, palette::waiting().0);
        // In the list too: the dot and the word.
        let mut row = agent_row(1, Status::Waiting);
        row.ask = Some("Finished".into());
        row.mark = crate::agent::status::Mark::Done;
        let items = crate::chrome::needs_you::list_items(&[row]);
        let l = crate::chrome::needs_you::dropdown_layout(winit::dpi::LogicalSize::new(900.0, 600.0), 880.0, &items);
        let frame = needs_you_frame(&crate::chrome::needs_you::NeedsYouMenu::new(items), &l, 1.0);
        let green = with_shape(&frame, RectShape::Circle).into_iter().filter(|r| r.colour == palette::done().0).count();
        assert_eq!(green, 1);
        assert!(frame.glyphs.iter().any(|g| g.colour == palette::done().0), "Idle, in the turn-end colour");
        // Whatever it was last heard to say (Claude's reminder that it
        // waits, say), a finished card says Finished.
        let said = |ask: &str| {
            let mut row = agent_row(1, Status::Waiting);
            row.ask = Some(ask.into());
            row.mark = crate::agent::status::Mark::Done;
            let items = crate::chrome::needs_you::list_items(&[row]);
            let l = crate::chrome::needs_you::dropdown_layout(winit::dpi::LogicalSize::new(900.0, 600.0), 880.0, &items);
            let frame = needs_you_frame(&crate::chrome::needs_you::NeedsYouMenu::new(items), &l, 1.0);
            frame.glyphs.iter().filter(|g| g.colour == palette::done().0).count()
        };
        assert_eq!(said("Claude is waiting for your input"), said("Finished"));
    }

    #[test]
    fn a_failed_tab_draws_a_red_dot() {
        use crate::agent::status::{Mark, Status};
        assert_eq!(tab_icon(Status::Waiting, Mark::Failed, Some("claude"), 3), marked_claude(Mark::Failed));
        assert_eq!(tab_icon(Status::Waiting, Mark::Failed, None, 3), TabIcon::Marked { glyph: None, mark: Mark::Failed, glow: GLOW_STEPS }, "the agent is gone, the mark stays");
        let (f, _) = draw_icons(&[marked_claude(Mark::Failed), marked_claude(Mark::Done), marked_claude(Mark::Asking)], 0, None);
        let dots = |c: Rgba| with_shape(&f, RectShape::Circle).into_iter().filter(|r| r.colour == c.0).count();
        assert_eq!((dots(palette::failed()), dots(palette::done()), dots(palette::waiting())), (1, 1, 1));
        let mut row = agent_row(1, Status::Waiting);
        row.ask = Some("Rate limit reached".into());
        row.mark = Mark::Failed;
        let items = crate::chrome::needs_you::list_items(&[row]);
        let l = crate::chrome::needs_you::dropdown_layout(winit::dpi::LogicalSize::new(900.0, 600.0), 880.0, &items);
        let frame = needs_you_frame(&crate::chrome::needs_you::NeedsYouMenu::new(items), &l, 1.0);
        assert_eq!(with_shape(&frame, RectShape::Circle).into_iter().filter(|r| r.colour == palette::failed().0).count(), 1);
        assert!(frame.glyphs.iter().any(|g| g.colour == palette::failed().0), "the reason, in red");
    }

    #[test]
    fn the_history_table_draws_its_rows_and_the_selection() {
        use crate::chrome::history_list::{HistoryMenu, Item, Pick, layout};
        let items = vec![
            Item::Run { run: 0, when: "Today 08:20".into(), summary: "2 tabs".into() },
            Item::Tab { pick: Pick::Tab { run: 0, window: 0, tab: 0 }, name: "claude — ridge".into(), doing: Some("Fix the strip".into()) },
            Item::Tab { pick: Pick::Tab { run: 0, window: 0, tab: 1 }, name: "shell — notes".into(), doing: None },
        ];
        let l = layout(winit::dpi::LogicalSize::new(900.0, 600.0), &items, 0);
        let mut menu = HistoryMenu::new(items);
        menu.move_selection(1);
        let mut frame = Frame::default();
        draw_history(&menu, &l, 1.0, &mut cache(), &mut frame);
        let at = |rect: Rect, colour: Rgba| frame.rects.iter().any(|r| r.pos == [rect.x, rect.y] && r.colour == colour.0);
        assert!(at(l.panel, palette::card()), "the panel");
        assert!(at(l.rows[1], palette::hover_button()) && !at(l.rows[0], palette::hover_button()), "only the selected row is lit");
        // Every row has text, and so do the title and the hint.
        for rect in l.rows.iter().chain([&l.title, &l.hint]) {
            assert!(frame.glyphs.iter().any(|g| g.pos[1] >= rect.y - 2.0 && g.pos[1] <= rect.y + rect.h), "{rect:?}");
        }
    }

    #[test]
    fn an_answer_being_typed_shows_in_place_of_other() {
        use crate::chrome::needs_you::{NeedsYouMenu, dropdown_layout, list_items};
        let mut row = agent_row(1, crate::agent::status::Status::Waiting);
        row.choices = vec!["Red".into(), "Blue".into()];
        let items = list_items(&[row]);
        let l = dropdown_layout(winit::dpi::LogicalSize::new(1200.0, 800.0), 1000.0, &items);
        let other = *l.choices[1].last().unwrap();
        let carets = |menu: &NeedsYouMenu| {
            let frame = needs_you_frame(menu, &l, 1.0);
            let inside = |r: &&RectInstance| r.pos[0] >= other.x && r.pos[1] >= other.y && r.pos[1] <= other.y + other.h;
            let caret = frame.rects.iter().filter(inside).filter(|r| r.size[0] <= 2.0 && r.colour == palette::close_button().0).count();
            let lit = frame.rects.iter().any(|r| r.pos == [other.x, other.y] && r.colour == palette::hover_button().0);
            (caret, lit)
        };
        let mut menu = NeedsYouMenu::new(items);
        assert_eq!(carets(&menu), (0, false));
        menu.start_typing(crate::pane::PaneId(1));
        menu.type_text("Green");
        assert_eq!(carets(&menu), (1, true));
    }

    #[test]
    fn the_find_bar_shows_the_query_and_the_count() {
        let rect = Rect { x: 500.0, y: 56.0, w: 340.0, h: 34.0 };
        let mut frame = Frame::default();
        draw_find("error", "3 of 12", rect, 1.0, &mut cache(), &mut frame);
        assert!(frame.rects.iter().any(|r| r.pos == [rect.x, rect.y] && r.colour == palette::card().0), "the panel");
        // The query on the left, the count on the right, a caret between.
        let xs: Vec<f32> = frame.glyphs.iter().map(|g| g.pos[0]).collect();
        assert!(xs.iter().any(|&x| x < rect.x + 80.0) && xs.iter().any(|&x| x > rect.x + 250.0), "{xs:?}");
        assert!(frame.rects.iter().any(|r| r.size[0] <= 2.0 && r.size[1] > 10.0), "a caret");
        // Nothing typed: a hint instead.
        let mut empty = Frame::default();
        draw_find("", "", rect, 1.0, &mut cache(), &mut empty);
        assert!(!empty.glyphs.is_empty());
    }

    #[test]
    fn waiting_script_without_an_agent_keeps_a_centred_amber_dot() {
        let script = tab_icon(crate::agent::status::Status::Waiting, Mark::Asking, None, 0);
        let (f, layout) = draw_icons(&[TabIcon::Prompt, script, TabIcon::Prompt], 0, None);
        let dots: Vec<_> = with_shape(&f, RectShape::Circle).into_iter().filter(|r| r.colour == palette::waiting().0).collect();
        assert_eq!(dots.len(), 1);
        let (cx, cy) = layout.tabs[1].icon.unwrap().centre();
        assert_eq!(dots[0].size, [16.0, 16.0]);
        assert_eq!([dots[0].pos[0] + 8.0, dots[0].pos[1] + 8.0], [cx * 2.0, cy * 2.0]);
    }

    fn working(agent: &str, frame: u8) -> TabIcon {
        use crate::agent::status::{Mark, Status};
        tab_icon(Status::Working, Mark::Asking, Some(agent), frame)
    }

    fn glyphs_at(frame: &Frame, at: Rect, scale: f32) -> Vec<&GlyphInstance> {
        let (x, y) = at.centre();
        frame.glyphs.iter().filter(|g| {
            (g.pos[0] + g.size[0] / 2.0 - x * scale).abs() <= 1.0
                && (g.pos[1] + g.size[1] / 2.0 - y * scale).abs() <= 1.0
        }).collect()
    }

    #[test]
    fn working_tabs_keep_their_own_stationary_icons_as_the_ring_turns() {
        let icons = [working("claude", 0), working("codex", 0), working("claude", 6)];
        assert_ne!(icons[0], icons[1], "the working state must retain agent identity");
        let (f, layout) = draw_icons(&icons, 0, None);
        let layers = |i: usize| {
            let slot = layout.tabs[i].icon.unwrap();
            let mut glyphs = glyphs_at(&f, slot, 2.0);
            assert_eq!(glyphs.len(), 2, "one stable icon and one ring");
            glyphs.sort_by(|a, b| a.size[0].total_cmp(&b.size[0]));
            let (icon, ring) = (glyphs[0], glyphs[1]);
            assert_eq!(ring.colour, palette::working().0);
            assert_ne!(icon.colour, ring.colour);
            assert!(ring.size[0] >= icon.size[0] + 8.0);
            assert!(ring.pos[0] + ring.size[0] < layout.tabs[i].title.unwrap().x * 2.0);
            (icon.uv_pos, ring.uv_pos)
        };
        let (claude, ring) = layers(0);
        let (codex, same_ring) = layers(1);
        let (same_claude, next_ring) = layers(2);
        assert_eq!(ring, same_ring);
        assert_ne!(claude, codex);
        assert_eq!(claude, same_claude);
        assert_ne!(ring, next_ring);
    }

    #[test]
    fn working_rings_fit_their_tabs_at_all_scales_and_skip_folded_tabs() {
        use crate::chrome::strip::StripExtras;
        let mut glyphs = cache();
        let titles = titles(25);
        let icons = vec![working("codex", 3); titles.len()];
        for scale in [1.0, 1.5, 2.0] {
            glyphs.set_scale(scale);
            for width in [500.0, 630.0, 1280.0] {
                let layout = layout_strip(width, titles.len(), 0, None, Platform::MacOs, StripExtras { hidden: 2, ..Default::default() });
                let view = StripView { standalone: &[], titles: &titles, active: 0, hovered: None, dragging: None, icons: &icons, awake: AwakeIcon::Holding, native_spinners: true, needs_you_open: false, context: &[], teams: &[] };
                let mut native = Frame::default();
                let rings = draw_strip(&view, &layout, scale, &mut glyphs, &mut native);
                assert_eq!(rings.len(), layout.tabs.iter().filter(|t| t.rect.w > 0.0).count());
                assert!(layout.tabs[1].icon.is_none());
                assert_eq!(rings.len() == titles.len() - 1, width == 1280.0);
                let mut drawn = Frame::default();
                let fallback = StripView { native_spinners: false, ..view };
                assert!(draw_strip(&fallback, &layout, scale, &mut glyphs, &mut drawn).is_empty());
                for (tab, ring) in layout.tabs.iter().filter(|t| t.rect.w > 0.0).zip(rings) {
                    assert_eq!(ring.centre(), tab.icon.unwrap().centre());
                    assert!(ring.x > tab.rect.x && ring.right() < tab.rect.right());
                    let still = glyphs_at(&native, ring, scale);
                    let both = glyphs_at(&drawn, ring, scale);
                    assert_eq!(still.len(), usize::from(ring.w >= 12.0));
                    assert_eq!(both.len(), still.len() + 1);
                    assert_eq!(both.last().unwrap().size, [(ring.w * scale).round(); 2]);
                    if let Some(icon) = still.first() {
                        assert_eq!(icon.pos, both[0].pos);
                        assert_eq!(icon.uv_pos, both[0].uv_pos);
                    }
                }
            }
        }
    }

    #[test]
    fn a_working_script_with_no_agent_shows_just_the_ring() {
        use crate::agent::status::{Mark, Status};
        let (f, layout) = draw_icons(&[tab_icon(Status::Working, Mark::Asking, None, 0)], 0, None);
        let glyphs = glyphs_at(&f, layout.tabs[0].icon.unwrap(), 2.0);
        assert_eq!(glyphs.len(), 1);
        assert_eq!(glyphs[0].colour, palette::working().0);
    }

    #[test]
    fn standalone_codex_has_a_warning_without_replacing_the_agent_icon_or_status_dot() {
        use crate::agent::status::{Mark, Status};
        let icons = [
            TabIcon::Agent(Icon::Codex),
            tab_icon(Status::Waiting, Mark::Done, Some("codex"), 0),
            TabIcon::Agent(Icon::Codex),
        ];
        let layout = layout_strip(1150.0, 3, 0, None, Platform::MacOs, Default::default());
        let titles = titles(3);
        let view = StripView { standalone: &[true, true, false], titles: &titles, active: 0, hovered: None,
            dragging: None, icons: &icons, awake: AwakeIcon::Off, native_spinners: false,
            needs_you_open: false, context: &[], teams: &[] };
        let mut f = Frame::default();
        draw_strip(&view, &layout, 2.0, &mut cache(), &mut f);
        assert_eq!(icon_glyph(&f, &layout, 0).colour, palette::waiting().0);
        assert_eq!(icon_glyph(&f, &layout, 1).colour, palette::waiting().0);
        assert_eq!(icon_glyph(&f, &layout, 2).colour, palette::title().0);
        assert_eq!(icon_glyph(&f, &layout, 0).uv_pos, icon_glyph(&f, &layout, 2).uv_pos);
        let title = layout.tabs[0].title.unwrap();
        assert!(f.glyphs.iter().filter(|g| title.contains(g.pos[0] / 2.0, g.pos[1] / 2.0)
            && g.colour == palette::waiting().0).count() >= 10);
        assert!(f.rects.iter().any(|r| r.colour == palette::done().0));
    }

    #[test]
    fn idle_agent_draws_its_glyph_in_title_colour() {
        let (f, layout) = draw_icons(&[TabIcon::Agent(Icon::Claude), TabIcon::Prompt], 0, None);
        let claude = icon_glyph(&f, &layout, 0);
        assert_eq!(claude.colour, palette::active_title().0);
        assert_ne!(claude.uv_pos, icon_glyph(&f, &layout, 1).uv_pos, "not the prompt glyph");
    }

    #[test]
    fn glyph_per_agent() {
        assert_eq!(agent_glyph("claude"), Icon::Claude);
        assert_eq!(agent_glyph("codex"), Icon::Codex);
        assert_eq!(agent_glyph("opencode"), Icon::Opencode);
        assert_eq!(agent_glyph("gemini"), Icon::Gemini);
        assert_eq!(agent_glyph("aider"), Icon::Ring);
    }

    #[test]
    fn tab_icon_follows_status() {
        use crate::agent::status::Mark;
        use crate::agent::status::Status;
        assert_eq!(tab_icon(Status::Shell, Mark::Asking, None, 3), TabIcon::Prompt);
        assert_eq!(tab_icon(Status::Working, Mark::Asking, Some("claude"), 3), TabIcon::Working { glyph: Some(Icon::Claude), frame: 3 });
        assert_eq!(tab_icon(Status::Waiting, Mark::Asking, Some("claude"), 3), marked_claude(Mark::Asking));
        assert_eq!(tab_icon(Status::Idle, Mark::Asking, Some("claude"), 3), TabIcon::Agent(Icon::Claude));
    }

    fn with_shape(f: &Frame, shape: RectShape) -> Vec<&RectInstance> {
        f.rects.iter().filter(|r| r.shape == shape as u32).collect()
    }

    #[test]
    fn strip_background_spans_the_width() {
        let (f, _) = draw(2, 0, None);
        let bg = &f.rects[0];
        assert_eq!(bg.colour, palette::strip().0);
        assert_eq!(bg.size, [1360.0 * 2.0, StripMetrics::HEIGHT * 2.0]);
    }

    #[test]
    fn the_tab_you_are_in_stands_out_from_the_rest() {
        let lum = |c: Rgba| c.0[0] + c.0[1] + c.0[2];
        // Its name is bright; the others sit well back.
        assert!(lum(palette::active_title()) > lum(palette::title()) * 1.45);
        assert!(lum(palette::title()) > lum(palette::folder()));
    }

    #[test]
    fn active_tab_draws_rounded_top_and_two_flares() {
        let (f, layout) = draw(3, 1, None);
        let tops = with_shape(&f, RectShape::RoundedTop);
        assert_eq!(tops.len(), 1);
        let tab = layout.tabs[1].rect;
        assert_eq!(tops[0].pos, [tab.x * 2.0, tab.y * 2.0]);
        assert_eq!(tops[0].colour, palette::active_tab().0);
        assert_eq!(with_shape(&f, RectShape::FlareLeft).len(), 1);
        assert_eq!(with_shape(&f, RectShape::FlareRight).len(), 1);
    }

    #[test]
    fn inactive_tabs_draw_no_fill_unless_hovered() {
        let (f, _) = draw(3, 0, None);
        assert_eq!(with_shape(&f, RectShape::RoundedTop).len(), 1, "only the active tab");
        let (f, _) = draw(3, 0, Some(StripHit::Tab(2)));
        let tops = with_shape(&f, RectShape::RoundedTop);
        assert_eq!(tops.len(), 2);
        assert!(tops.iter().any(|r| r.colour == palette::hover_tab().0));
    }

    #[test]
    fn a_tab_shows_how_full_its_agents_context_is() {
        let t = titles(3);
        let layout = layout_strip(1360.0, 3, 0, None, Platform::MacOs, Default::default());
        let view = StripView { standalone: &[], titles: &t, active: 0, hovered: None, dragging: None, icons: &[TabIcon::Prompt; 3], awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[Some(50), None, Some(90)], teams: &[] };
        let mut f = Frame::default();
        draw_strip(&view, &layout, 1.0, &mut cache(), &mut f);
        let bars = |colour: Rgba| f.rects.iter().filter(|r| r.colour == colour.0 && r.size[1] == CONTEXT_BAR_H).cloned().collect::<Vec<_>>();
        let (calm, high) = (bars(palette::context_bar()), bars(palette::waiting()));
        assert_eq!((calm.len(), high.len()), (1, 1), "none for the tab that says nothing");
        let (first, third) = (layout.tabs[0].rect, layout.tabs[2].rect);
        // Half full: half the tab's inner width, along its bottom edge.
        let inner = first.w - 2.0 * CONTEXT_BAR_INSET;
        assert_eq!(calm[0].pos, [first.x + CONTEXT_BAR_INSET, first.y + first.h - CONTEXT_BAR_H]);
        assert!((calm[0].size[0] - inner * 0.5).abs() < 0.01);
        // Nearly full: the waiting colour.
        assert!(high[0].pos[0] >= third.x && (high[0].size[0] - (third.w - 2.0 * CONTEXT_BAR_INSET) * 0.9).abs() < 0.01);
    }

    #[test]
    fn each_tab_draws_icon_and_title_glyphs() {
        let (f, layout) = draw(3, 0, None);
        for tab in &layout.tabs {
            let (x0, x1) = (tab.rect.x * 2.0, tab.rect.right() * 2.0);
            let inside = f.glyphs.iter().filter(|g| g.pos[0] >= x0 && g.pos[0] < x1).count();
            // prompt icon + "zshN — ~" (at least 4 glyphs) + close ×
            assert!(inside >= 6, "{inside} glyphs in tab at {x0}");
        }
    }

    #[test]
    fn hovered_close_gets_a_circle() {
        let (f, _) = draw(3, 0, Some(StripHit::Close(1)));
        let circles: Vec<_> =
            with_shape(&f, RectShape::Circle).into_iter().filter(|r| r.colour == palette::hover_button().0).collect();
        assert_eq!(circles.len(), 1);
    }

    #[test]
    fn card_draws_panel_buttons_and_text() {
        use crate::chrome::confirm::{CloseScope, card_layout};
        let card = ConfirmCard { scope: CloseScope::Window, programs: vec!["claude".into()] };
        let layout = card_layout(winit::dpi::LogicalSize::new(1000.0, 700.0));
        let mut frame = Frame::default();
        draw_card(&card, &layout, 2.0, &mut cache(), &mut frame);
        let rounded = with_shape(&frame, RectShape::RoundedAll);
        let panel = rounded.iter().find(|r| r.colour == palette::card().0).expect("panel");
        assert_eq!(panel.pos, [layout.card.x * 2.0, layout.card.y * 2.0]);
        assert_eq!(panel.radius, CardMetrics::RADIUS * 2.0);
        let close = rounded.iter().find(|r| r.colour == palette::close_button().0).expect("Close button");
        assert_eq!(close.pos, [layout.close.x * 2.0, layout.close.y * 2.0]);
        assert!(rounded.iter().any(|r| r.colour == palette::cancel_button().0), "Cancel button");
        // "Close" is drawn inside its button, in the dark text colour.
        let (x0, x1) = (layout.close.x * 2.0, layout.close.right() * 2.0);
        let label = frame.glyphs.iter().filter(|g| g.pos[0] >= x0 && g.pos[0] < x1 && g.colour == palette::close_button_text().0);
        assert_eq!(label.count(), 5, "C-l-o-s-e");
        assert!(frame.glyphs.iter().any(|g| g.colour == palette::card_body().0), "body text");
    }

    #[test]
    fn a_dragged_tab_is_lifted_above_the_others() {
        // On a layer of its own, drawn after the strip: the tabs it passes
        // over are hidden under it, text and all.
        let layout = layout_strip(1360.0, 3, 1, None, Platform::MacOs, Default::default());
        let t = titles(3);
        let view = StripView { standalone: &[], titles: &t, active: 1, hovered: None, dragging: Some((1, 300.0)), icons: &[TabIcon::Prompt; 3], awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[], teams: &[] };
        let (mut base, mut lifted) = (Frame::default(), Frame::default());
        draw_strip_layers(&view, &layout, 2.0, &mut cache(), &mut TitleWidths::default(), &mut base, &mut lifted);
        assert!(with_shape(&base, RectShape::RoundedTop).is_empty(), "its body isn't in the strip's layer");
        let tops = with_shape(&lifted, RectShape::RoundedTop);
        assert_eq!(tops.len(), 1);
        assert_eq!(tops[0].colour[3], 1.0, "opaque");
        assert!(!lifted.glyphs.is_empty(), "its title and icons travel with it");
        // Not dragging: nothing is lifted.
        let still = StripView { dragging: None, ..view };
        let (mut base, mut lifted) = (Frame::default(), Frame::default());
        draw_strip_layers(&still, &layout, 2.0, &mut cache(), &mut TitleWidths::default(), &mut base, &mut lifted);
        assert!(lifted.rects.is_empty() && lifted.glyphs.is_empty());
        assert_eq!(with_shape(&base, RectShape::RoundedTop).len(), 1);
    }

    #[test]
    fn dragged_tab_follows_the_pointer_and_draws_last() {
        let layout = layout_strip(1360.0, 3, 1, None, Platform::MacOs, Default::default());
        let t = titles(3);
        let view = StripView { standalone: &[], titles: &t, active: 1, hovered: None, dragging: Some((1, 700.0)), icons: &[TabIcon::Prompt; 3], awake: AwakeIcon::Off, native_spinners: false, needs_you_open: false, context: &[], teams: &[] };
        let mut frame = Frame::default();
        draw_strip(&view, &layout, 2.0, &mut cache(), &mut frame);
        let tops = with_shape(&frame, RectShape::RoundedTop);
        assert_eq!(tops.len(), 1);
        assert_eq!(tops[0].pos[0], 700.0 * 2.0, "the active (dragged) tab is drawn at the pointer");
        // Its glyphs come after every other tab's glyphs.
        let last = frame.glyphs.last().unwrap();
        assert!(last.pos[0] >= 1400.0, "{:?}", last.pos);
    }
}
