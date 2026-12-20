use super::*;
use crate::{
    chrome::strip::{Rect, StripMetrics},
    render::{cells::Frame, glyphs::GlyphCache},
};
use std::collections::HashSet;
use winit::dpi::LogicalSize;
mod draw;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Action {
    Close,
    Page(isize),
    Toggle(usize),
    Copy,
    Source,
    Zoom(f32),
    Select(usize),
    Location(usize),
    Next(isize),
    Scroll(f32),
    None,
}
struct Line {
    index: usize,
    start: usize,
    text: String,
    style: Style,
    depth: usize,
    top: f32,
    h: f32,
    first: bool,
}
pub(crate) struct Viewer {
    pages: Vec<Arc<Document>>,
    page: usize,
    source: bool,
    toggled: HashSet<usize>,
    selected: Option<usize>,
    lines: Vec<Line>,
    width: f32,
    offset: f32,
    total: f32,
    height: f32,
    zoom: f32,
    pan: [f32; 2],
    drag: Option<(f32, f32)>,
    hits: Vec<(Rect, Action)>,
    pub(crate) notice: Option<String>,
}
impl Viewer {
    pub(crate) fn new(pages: Vec<Arc<Document>>) -> Self {
        assert!(!pages.is_empty());
        Self {
            pages,
            page: 0,
            source: false,
            toggled: Default::default(),
            selected: None,
            lines: vec![],
            width: -1.,
            offset: 0.,
            total: 0.,
            height: 0.,
            zoom: 1.,
            pan: [0.; 2],
            drag: None,
            hits: vec![],
            notice: None,
        }
    }
    pub(crate) fn hit(&self, (x, y): (f32, f32)) -> Action {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map_or(Action::None, |a| a.1)
    }
    pub(crate) fn start_drag(&mut self, pos: (f32, f32)) {
        if self.is_image() && self.zoom > 1. && self.hit(pos) == Action::None {
            self.drag = Some(pos)
        }
    }
    pub(crate) fn end_drag(&mut self) {
        self.drag = None;
    }
    pub(crate) fn motion(&mut self, pos: (f32, f32)) -> bool {
        if let Some((x, y)) = self.drag {
            self.pan[0] += pos.0 - x;
            self.pan[1] += pos.1 - y;
            self.drag = Some(pos);
            return true;
        }
        false
    }
    pub(crate) fn is_image(&self) -> bool {
        !self.pages[self.page].images.is_empty()
    }
    pub(crate) fn location(&self, i: usize) -> Option<&str> {
        self.pages[self.page].rows.get(i).map(|r| r.text.as_str())
    }
    pub(crate) fn copy(&self) -> String {
        let doc = &self.pages[self.page];
        if !self.source
            && doc.kind == Kind::Commands
            && let Some(idx) = self.selected
        {
            let start = (0..=idx).rev().find(|i| doc.rows[*i].group).unwrap_or(idx);
            if let Some(range) = &doc.rows[start].copy {
                return doc.source[range.clone()].to_owned();
            }
        }
        doc.source.clone()
    }
    pub(crate) fn act(&mut self, action: Action) {
        self.notice = None;
        match action {
            Action::Page(by) => {
                // A second key event can arrive before the new page is drawn.
                self.lines.clear();
                self.page =
                    (self.page as isize + by).rem_euclid(self.pages.len() as isize) as usize;
                self.source = false;
                self.selected = None;
                self.toggled.clear();
                self.offset = 0.;
                self.width = -1.;
                self.zoom = 1.;
                self.pan = [0.; 2];
            }
            Action::Source if !self.is_image() => {
                self.lines.clear();
                self.source = !self.source;
                self.offset = 0.;
                self.selected = None;
                self.width = -1.;
            }
            Action::Zoom(by) if self.is_image() => {
                self.zoom = if by == 0. {
                    1.
                } else {
                    (self.zoom * by).clamp(1., 8.)
                };
                if self.zoom == 1. {
                    self.pan = [0.; 2];
                }
            }
            Action::Select(i) => self.selected = Some(i),
            Action::Toggle(i)
                if !self.source && self.pages[self.page].rows.get(i).is_some_and(|r| r.group) =>
            {
                self.lines.clear();
                if !self.toggled.remove(&i) {
                    self.toggled.insert(i);
                }
                self.selected = Some(i);
                self.width = -1.;
            }
            Action::Next(by) if !self.source => {
                let groups: Vec<_> = self
                    .lines
                    .iter()
                    .filter(|l| l.first && self.pages[self.page].rows[l.index].group)
                    .collect();
                if groups.is_empty() {
                    self.offset += by as f32 * 32.;
                } else {
                    let pos = groups.iter().position(|l| Some(l.index) == self.selected);
                    let idx = pos.map_or(0, |i| {
                        (i as isize + by).rem_euclid(groups.len() as isize) as usize
                    });
                    let l = groups[idx];
                    self.selected = Some(l.index);
                    if l.top < self.offset || l.top + l.h > self.offset + self.height {
                        self.offset = l.top;
                    }
                }
            }
            Action::Scroll(px) => self.offset += px,
            _ => {}
        }
        self.offset = self.offset.clamp(0., (self.total - self.height).max(0.));
        self.hits.clear();
    }
    pub(crate) fn toggle(&self) -> Action {
        self.selected.map_or(Action::None, Action::Toggle)
    }
    fn reflow(&mut self, width: f32) {
        if self.width == width {
            return;
        }
        self.width = width;
        self.lines.clear();
        let doc = &self.pages[self.page];
        let mut top = 8.;
        let mut fold = None;
        if self.source {
            for (index, text) in doc.source.lines().enumerate() {
                append(
                    &mut self.lines,
                    &mut top,
                    index,
                    &Row::new(Style::Code, text),
                    width,
                )
            }
        } else {
            for (index, row) in doc.rows.iter().enumerate() {
                if fold.is_some_and(|d| row.depth > d) {
                    continue;
                }
                fold = None;
                if row.group {
                    if self.selected.is_none() {
                        self.selected = Some(index)
                    }
                    if row.folded ^ self.toggled.contains(&index) {
                        fold = Some(row.depth);
                    }
                }
                append(&mut self.lines, &mut top, index, row, width)
            }
        }
        self.total = top + 8.;
    }
    pub(crate) fn draw(
        &mut self,
        size: LogicalSize<f32>,
        scale: f32,
        cache: &mut GlyphCache,
        panel: &mut Frame,
        body: &mut Frame,
    ) {
        let top = StripMetrics::HEIGHT;
        let w = size.width.max(1.);
        let h = (size.height - top).max(1.);
        let head = if h < 180. { 40. } else { 56. };
        let footer = if h < 180. { 0. } else { 36. };
        self.height = (h - head - footer).max(1.);
        self.hits.clear();
        let area = Rect {
            x: 0.,
            y: top + head,
            w,
            h: self.height,
        };
        body.clip = Some([0., area.y * scale, w * scale, area.h * scale]);
        self.reflow(w);
        self.offset = self.offset.min((self.total - self.height).max(0.));
        self.paint(size, scale, cache, panel, body, area);
    }
}
fn append(lines: &mut Vec<Line>, top: &mut f32, index: usize, row: &Row, width: f32) {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let indent = row.depth.min(10);
    let inner = (width - 90. - indent as f32 * 16.).max(40.);
    let h = match row.style {
        Style::Heading => 40.,
        Style::Subhead | Style::Command => 34.,
        Style::Code | Style::Add | Style::Remove => 21.,
        Style::Node => row.flow.as_ref().map_or(24., |f| f.height(inner)),
        Style::Bar => 42.,
        _ => 26.,
    };
    let char_w = match row.style {
        Style::Heading => 14.,
        Style::Subhead => 11.,
        _ => 8.5,
    };
    let limit = ((inner / char_w) as usize).max(6);
    let mut start = 0;
    let mut push = |text: String, first| {
        let len = text.len();
        lines.push(Line {
            index,
            start,
            text,
            style: row.style,
            depth: indent,
            top: *top,
            h,
            first,
        });
        *top += h;
        start += len;
    };
    if row.style == Style::Table || (row.style == Style::Hunk && row.text.ends_with('\t')) {
        push(row.text.clone(), true);
        return;
    }
    let mut part = String::new();
    let mut count = 0;
    let mut first = true;
    for g in row.text.graphemes(true) {
        let g = if g == "\t" { "    " } else { g };
        let n = g.width().max(1);
        if count + n > limit && !part.is_empty() {
            push(std::mem::take(&mut part), first);
            count = 0;
            first = false;
        }
        part.push_str(g);
        count += n;
    }
    push(part, first)
}
