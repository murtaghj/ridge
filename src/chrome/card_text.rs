//! Measure agent cards once per text, window width and scale. Layout,
//! rendering, hit testing and keyboard scrolling all read the same lines.

use std::sync::Arc;

use super::needs_you::{ListItem, ListMetrics as L};
use crate::agent::board::AgentRow;
use crate::render::glyphs::GlyphCache;
use crate::render::ui_text::{Face, grapheme_widths, text_widths};

/// Keep the most recently typed grapheme beside the caret at any scale.
pub fn draft_tail(cache: &GlyphCache, text: &str, px: f32, room: f32) -> String {
    let glyphs = grapheme_widths(cache, text, px, 400);
    let parts: Vec<_> = glyphs
        .iter()
        .map(|(range, w)| (&text[range.clone()], *w))
        .collect();
    let ellipsis = grapheme_widths(cache, "…", px, 400)
        .iter()
        .map(|(_, w)| w)
        .sum();
    let fit = super::fit::fit_end(&parts, 0..parts.len(), ellipsis, room);
    super::fit::runs(&parts, &fit, parts.len())
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

#[derive(Debug, PartialEq)]
pub struct CardText {
    width: f32,
    scale: f32,
    pub ask: Vec<String>,
    pub inset: Vec<(String, bool)>,
    pub choices: Vec<Vec<String>>,
    pub shortened: Vec<bool>,
}

/// Shape only changed cards. The agent's actual answers stay in PaneStatus.
pub fn prepare(
    items: &mut [ListItem],
    previous: &[ListItem],
    width: f32,
    scale: f32,
    cache: &GlyphCache,
) {
    // Collect first so each row can reuse a previously measured card.
    let tracks: Vec<_> = super::needs_you::tracks(items, width).collect();
    for track in tracks {
        let width = track.width;
        for i in track.start..=track.start + usize::from(track.paired) {
            let (measured, remaining) = items.split_at_mut(i);
            if let ListItem::Entry(card) = &mut remaining[0] {
                card.measured = (width.to_bits(),scale.to_bits());
                if let Some(ListItem::Entry(old)) = previous.get(i)
                    && old.measured == card.measured && old.message == card.message && old.context == card.context
                    && old.subject_weight() == card.subject_weight() && old.background == card.background {
                    card.lines.clone_from(&old.lines);
                    card.subject_lines = old.subject_lines;
                    card.background_line.clone_from(&old.background_line);
                    continue;
                }
                let room = (width - 40.0).max(1.0);
                let font = Font { face: Face::Interface, cache, scale, size: L::OPTION_PX, weight: 400 };
                let subject = Font { weight: card.subject_weight(), ..font };
                let has_context = !card.context.is_empty() && card.context != card.message;
                card.lines = subject.wrap(&card.message,room,room,if has_context {2} else {4},false);
                card.subject_lines = card.lines.len();
                if has_context {
                    card.lines.extend(font.wrap(&card.context,room,room,2,false));
                }
                if !card.background.is_empty() {
                    let hint = Font { size: L::DETAIL_PX, ..font };
                    card.background_line = hint.wrap(&card.background, room, room, 1, false)
                        .into_iter().next().unwrap_or_default();
                } else {
                    card.background_line.clear();
                }
                continue;
            }
            let ListItem::Row(row) = &mut remaining[0] else {
                continue;
            };
            if super::needs_you::is_compact(row) {
                continue;
            }
            // A common prompt may be waiting in many panes. Share only the
            // measured lines. Request identities, drafts and replies stay local.
            let cached = previous
                .get(i)
                .into_iter()
                .chain(measured.iter().rev())
                .chain(previous.iter())
                .find_map(|item| {
                    let ListItem::Row(old) = item else {
                        return None;
                    };
                    let lines = old.lines.as_ref()?;
                    (lines.width == width
                        && lines.scale == scale
                        && old.ask == row.ask
                        && old.choices == row.choices
                        && old.detail == row.detail
                        && old.always == row.always
                        && old.hour == row.hour
                        && old.answerable == row.answerable
                        && old.mark == row.mark)
                        .then(|| Arc::clone(lines))
                });
            row.lines =
                Some(cached.unwrap_or_else(|| Arc::new(CardText::new(row, width, scale, cache))));
        }
    }
}

/// Keep the distinguishing suffix even for options too long to shape in full.
fn choice_preview(value: &str) -> String {
    use crate::agent::hooks::QUESTION_MAX;
    use unicode_segmentation::UnicodeSegmentation;
    let clean = value;
    if clean.len() <= QUESTION_MAX || clean.graphemes(true).nth(QUESTION_MAX).is_none() {
        return clean.to_owned();
    }
    let start = clean
        .grapheme_indices(true)
        .nth(QUESTION_MAX / 2)
        .unwrap()
        .0;
    let end = clean
        .grapheme_indices(true)
        .rev()
        .nth(QUESTION_MAX / 2 - 2)
        .unwrap()
        .0;
    format!("{}…{}", &clean[..start], &clean[end..])
}

impl CardText {
    fn new(row: &AgentRow, card_width: f32, scale: f32, cache: &GlyphCache) -> Self {
        let width = card_width - L::TEXT_X - L::TEXT_RIGHT;
        let text = Font {
            face: Face::Interface,
            weight: 400,
            cache,
            scale,
            size: L::OPTION_PX,
        };
        let small = Font {
            size: L::DETAIL_PX,
            ..text
        };
        let question = Font {
            size: L::ASK_PX,
            ..text
        };
        let max = if row.answerable {
            // Approval requires seeing the whole question, including
            // sandbox and cancellation notices in narrow windows.
            usize::MAX
        } else if !super::needs_you::has_choices(row)
            && row.mark != crate::agent::status::Mark::Failed
        {
            L::ASK_LINES
        } else {
            L::ASK_LINES_QUESTION
        };
        let ask = row
            .ask
            .as_deref()
            .map(|s| question.wrap(s, width, width, max, false))
            .unwrap_or_default();
        let mut inset = Vec::new();
        let box_width = width - 18.0;
        if let Some(detail) = &row.detail {
            inset.extend(
                Font { face: Face::Command, ..small }
                    .wrap(detail, box_width, box_width, usize::MAX, false)
                    .into_iter()
                    .map(|line| (line, false)),
            );
        }
        if let Some(always) = row.always.as_ref().filter(|_| row.answerable) {
            inset.extend(
                small
                    .wrap(
                        &super::needs_you::coverage(always, row.hour),
                        box_width,
                        box_width,
                        usize::MAX,
                        false,
                    )
                    .into_iter()
                    .map(|line| (line, true)),
            );
        }
        let (_, button_width) = L::choice_bounds(card_width);
        let inner = button_width - L::CHOICE_TEXT_X - L::CHOICE_TEXT_RIGHT;
        let mut shortened = Vec::new();
        let choices = row
            .choices
            .iter()
            .map(|label| {
                let preview = choice_preview(label);
                let limit = inner - L::CHOICE_INDENT;
                let (lines, cut) =
                    text.wrap_checked(&preview, limit, limit, L::CHOICE_MAX_LINES, true);
                let review = cut || preview != *label;
                shortened.push(review);
                if review {
                    let prefix = text.width("Review  ", 500);
                    text.wrap(&preview, limit - prefix, limit, L::CHOICE_MAX_LINES, true)
                } else {
                    lines
                }
            })
            .collect();
        Self {
            width: card_width,
            scale,
            ask,
            inset,
            choices,
            shortened,
        }
    }
}

/// The full option is measured only when someone asks to inspect it.
pub fn review_lines(cache: &GlyphCache, text: &str, scale: f32, room: f32) -> Vec<String> {
    Font {
        face: Face::Interface,
        weight: 400,
        cache,
        scale,
        size: L::OPTION_PX,
    }
    .wrap(text, room, room, usize::MAX, false)
}

struct Font<'a> {
    face: Face,
    weight: u16,
    cache: &'a GlyphCache,
    scale: f32,
    size: f32,
}

impl Font<'_> {
    fn width(&self, text: &str, weight: u16) -> f32 {
        text_widths(self.face, self.cache, text, self.size * self.scale, weight)
            .iter()
            .map(|(_, w)| w)
            .sum::<f32>()
            / self.scale
    }

    /// Prefer word boundaries. A single long word wraps at grapheme boundaries.
    /// Leave space for rounding and kerning at each cut. Keep a choice's
    /// suffix when truncating so similar options can still be distinguished.
    fn wrap(&self, text: &str, first: f32, rest: f32, max: usize, keep_end: bool) -> Vec<String> {
        self.wrap_checked(text, first, rest, max, keep_end).0
    }

    fn wrap_checked(
        &self,
        text: &str,
        first: f32,
        rest: f32,
        max: usize,
        keep_end: bool,
    ) -> (Vec<String>, bool) {
        let text = text.trim();
        let glyphs = text_widths(self.face, self.cache, text, self.size * self.scale, self.weight);
        let mut lines = Vec::new();
        let mut start = 0;
        while start < glyphs.len() && lines.len() < max {
            let room = (if lines.is_empty() { first } else { rest } - 2.0).max(1.0) * self.scale;
            let mut used = 0.0;
            let mut end = start;
            let mut split = None;
            while end < glyphs.len() {
                let (range, w) = &glyphs[end];
                if text[range.clone()].trim().is_empty() {
                    split = Some(end);
                }
                if used + w > room {
                    break;
                }
                used += w;
                end += 1;
            }
            if end < glyphs.len() && lines.len() + 1 == max {
                let mut left = room - self.width("…", self.weight) * self.scale;
                if keep_end {
                    let mut tail = glyphs.len();
                    while tail > start && glyphs[tail - 1].1 <= left {
                        tail -= 1;
                        left -= glyphs[tail].1;
                    }
                    let at = glyphs.get(tail).map_or(text.len(), |g| g.0.start);
                    lines.push(format!("…{}", text[at..].trim_start()));
                } else {
                    let mut cut = start;
                    while cut < end && glyphs[cut].1 <= left {
                        left -= glyphs[cut].1;
                        cut += 1;
                    }
                    lines.push(format!(
                        "{}…",
                        text[glyphs[start].0.start..glyphs[cut].0.start].trim_end()
                    ));
                }
                return (lines, true);
            }
            if end < glyphs.len() {
                end = split.filter(|&at| at > start).unwrap_or(end);
            }
            end = end.max(start + 1);
            lines.push(
                text[glyphs[start].0.start..glyphs[end - 1].0.end]
                    .trim_end()
                    .to_string(),
            );
            start = end;
            while start < glyphs.len() && text[glyphs[start].0.clone()].trim().is_empty() {
                start += 1;
            }
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        (lines, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_lines_fit_at_the_weight_used_to_draw_them() {
        let cache = GlyphCache::new(13.0, 2.0);
        let text = "Which version should the new parcel export contract use, and what exact field order do you want for it?";
        let font = Font { face: Face::Interface, cache: &cache, scale: 2.0, size: L::OPTION_PX, weight: 500 };
        for room in [244.0, 548.0, 608.0] {
            let lines = font.wrap(text, room, room, 4, false);
            assert_eq!(lines.join(" "), text);
            assert!(lines.iter().all(|line| font.width(line, 500) <= room));
        }
        let preview = font.wrap(text, 244.0, 244.0, 1, false);
        assert!(preview[0].ends_with('…'));
        assert!(font.width(&preview[0], 500) <= 244.0);
    }

    #[test]
    fn permission_details_use_fixed_pitch_and_wrap_at_the_drawn_width() {
        let cache = GlyphCache::new(13.0, 2.0);
        let command = Font { face: Face::Command, cache: &cache, scale: 2.0, size: L::DETAIL_PX, weight: 400 };
        assert_eq!(command.width("iiii", 400), command.width("WWWW", 400));
        let text = "git diff -- src/über-long-folder/file.rs --stat";
        let lines = command.wrap(text, 130.0, 130.0, usize::MAX, false);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|s| command.width(s, 400) <= 130.0));
        assert_eq!(lines.concat().replace(' ', ""), text.replace(' ', ""));
    }

    #[test]
    fn a_unicode_draft_keeps_its_end_visible_next_to_the_caret() {
        let cache = GlyphCache::new(13.0, 2.0);
        let text = format!("{}最終👋🏼", "全幅".repeat(60));
        let px = L::OPTION_PX * 2.0;
        let tail = draft_tail(&cache, &text, px, 360.0);
        assert!(tail.starts_with('…') && tail.ends_with("最終👋🏼"));
        let width = grapheme_widths(&cache, &tail, px, 400)
            .into_iter()
            .map(|(_, w)| w)
            .sum::<f32>();
        assert!(width <= 360.0);
    }
}
