//! Inspect a shortened answer without losing the list's place.

use super::needs_you::{ListItem, NeedsYouMenu};
use super::strip::Rect;
use crate::agent::answers::{Response, Submission};
use crate::agent::hooks::Answer;
use crate::pane::PaneId;
use crate::render::glyphs::GlyphCache;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Back,
    Previous,
    Next,
    Choose,
}

pub struct Review {
    pub pane: PaneId,
    index: usize,
    pub panel: Rect,
    pub title: String,
    pub verb: &'static str,
    lines: Vec<String>,
    start: usize,
    count: usize,
    wheel: f32,
}

impl Review {
    pub const LINE: f32 = 22.0;
    pub const PAD: f32 = 14.0;

    pub fn visible(&self) -> &[String] {
        &self.lines[self.start..(self.start + self.count).min(self.lines.len())]
    }

    pub fn progress(&self) -> String {
        format!(
            "{}–{} of {}",
            self.start + 1,
            self.start + self.visible().len(),
            self.lines.len()
        )
    }

    pub fn controls(&self) -> [(Action, Rect, bool); 4] {
        let p = self.panel;
        let y = p.y + p.h - 42.0;
        let w = ((p.w - 2.0 * Self::PAD - 84.0) * 0.5).min(90.0);
        let button = |x, w| Rect { x, y, w, h: 28.0 };
        let mid = p.x + p.w * 0.5;
        [
            (Action::Back, button(p.x + Self::PAD, w), true),
            (Action::Previous, button(mid - 36.0, 32.0), self.start > 0),
            (
                Action::Next,
                button(mid + 4.0, 32.0),
                self.start + self.count < self.lines.len(),
            ),
            (Action::Choose, button(p.right() - Self::PAD - w, w), true),
        ]
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Action> {
        if !self.panel.contains(x, y) {
            return Some(Action::Back);
        }
        self.controls()
            .into_iter()
            .find_map(|(action, rect, on)| (on && rect.contains(x, y)).then_some(action))
    }

    pub fn scroll(&mut self, dy: f32) {
        self.wheel += dy;
        let by = (self.wheel / Self::LINE).trunc() as isize;
        self.wheel -= by as f32 * Self::LINE;
        self.start = self
            .start
            .saturating_add_signed(by)
            .min(self.lines.len().saturating_sub(self.count));
    }
}

impl NeedsYouMenu {
    pub fn inspect(
        &mut self,
        pane: PaneId,
        index: usize,
        panel: Rect,
        scale: f32,
        cache: &GlyphCache,
    ) {
        if !self.presented() || self.review.is_some() || panel.w < 220.0 || panel.h < 120.0 {
            return;
        }
        let Some(row) = self.items.iter().find_map(|item| match item {
            ListItem::Row(row) if row.pane == pane => Some(row),
            _ => None,
        }) else {
            return;
        };
        if row.lines.as_ref().and_then(|l| l.shortened.get(index)) != Some(&true) {
            return;
        }
        let Some(text) = row.choices.get(index) else {
            return;
        };
        let verb = match row.ticked.as_ref().and_then(|t| t.get(index)) {
            Some(true) => "Untick",
            Some(false) => "Tick",
            None => "Choose",
        };
        self.review = Some(Review {
            pane,
            index,
            panel,
            verb,
            title: format!("Choice {}  ·  {}", index + 1, row.title),
            lines: super::card_text::review_lines(cache, text, scale, panel.w - 2.0 * Review::PAD),
            start: 0,
            wheel: 0.0,
            count: ((panel.h - 92.0) / Review::LINE).floor() as usize,
        });
        self.stop_typing();
        self.invalidate_frame();
    }

    pub fn review_action(&mut self, action: Action) -> Option<Submission> {
        if !self.presented() {
            return None;
        }
        let review = self.review.as_mut()?;
        match action {
            Action::Next | Action::Previous => {
                let sign = if action == Action::Next { 1.0 } else { -1.0 };
                review.scroll(sign * review.count as f32 * Review::LINE);
                None
            }
            Action::Back | Action::Choose => {
                let r = self.review.take()?;
                let submission = if action == Action::Choose {
                    let Some(submission) = self.submission(r.pane, Response::Button(Answer::Choice(r.index as u8))) else {
                        self.review = Some(r);
                        return None;
                    };
                    Some(submission)
                } else {
                    None
                };
                self.invalidate_frame();
                submission
            }
        }
    }
}
