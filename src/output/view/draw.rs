use super::*;
use crate::{
    chrome::draw::palette as p,
    render::{
        cells::{GlyphInstance, ImageRow, RectInstance, RectShape},
        ui_text::{Face, UiRun, layout_text, line_height},
    },
    theme::Rgba,
};
struct Paint<'a> {
    cache: &'a mut GlyphCache,
    frame: &'a mut Frame,
    s: f32,
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
fn rgb(hex: u32) -> Rgba {
    Rgba::from_hex(hex)
}
impl Paint<'_> {
    fn fill(&mut self, r: Rect, c: Rgba, radius: f32) {
        if r.w <= 0. || r.h <= 0. {
            return;
        }
        let s = self.s;
        self.frame.rects.push(RectInstance::shaped(
            r.x * s,
            r.y * s,
            r.w * s,
            r.h * s,
            c,
            if radius > 0. {
                RectShape::RoundedAll
            } else {
                RectShape::Plain
            },
            radius * s,
        ));
    }
    fn text(&mut self, r: Rect, text: &str, size: f32, weight: u16, c: Rgba, mono: bool) {
        if r.w <= 0. || text.is_empty() {
            return;
        }
        let runs = [UiRun {
            text: text.to_owned(),
            colour: c,
            weight,
        }];
        self.runs(r, &runs, size, mono);
    }
    fn runs(&mut self, r: Rect, runs: &[UiRun], size: f32, mono: bool) {
        let px = size * self.s;
        let origin = [
            (r.x * self.s).round(),
            ((r.y + r.h / 2.) * self.s - line_height(px) / 2.).round(),
        ];
        layout_text(
            if mono { Face::Command } else { Face::Interface },
            self.cache,
            runs,
            px,
            origin,
            r.w * self.s,
            &mut self.frame.glyphs,
        );
    }
    fn button(&mut self, hits: &mut Vec<(Rect, Action)>, r: Rect, label: &str, act: Action) {
        self.fill(r, p::row_selected(), 6.);
        self.text(
            rect(r.x + 10., r.y, r.w - 12., r.h),
            label,
            12.,
            600,
            p::active_title(),
            false,
        );
        hits.push((r, act));
    }
}
impl Viewer {
    pub(super) fn paint(
        &mut self,
        size: LogicalSize<f32>,
        s: f32,
        cache: &mut GlyphCache,
        panel: &mut Frame,
        body: &mut Frame,
        area: Rect,
    ) {
        let doc = &self.pages[self.page];
        let y = StripMetrics::HEIGHT;
        let h = area.y - y;
        let mut ui = Paint {
            cache,
            frame: panel,
            s,
        };
        ui.fill(
            rect(0., y, size.width, size.height - y),
            p::active_tab(),
            0.,
        );
        ui.fill(rect(0., y, area.w, h), p::card(), 0.);
        ui.fill(rect(0., area.y - 1., area.w, 1.), p::separator(), 0.);
        let mut right = area.w - 12.;
        let mut button = |w: f32, label: &str, a: Action| {
            right -= w;
            ui.button(
                &mut self.hits,
                rect(right, y + (h - 28.) / 2., w, 28.),
                label,
                a,
            );
            right -= 7.;
        };
        button(30., "×", Action::Close);
        if area.w > 345. {
            if !doc.images.is_empty() {
                button(30., "+", Action::Zoom(1.25));
                button(
                    58.,
                    &format!("{}%", (self.zoom * 100.).round()),
                    Action::Zoom(0.),
                );
                button(30., "−", Action::Zoom(0.8));
            } else {
                if area.w > 530. {
                    button(
                        if doc.kind == Kind::Commands {
                            100.
                        } else {
                            58.
                        },
                        if doc.kind == Kind::Commands && !self.source {
                            "Copy block"
                        } else {
                            "Copy"
                        },
                        Action::Copy,
                    );
                }
                button(
                    74.,
                    if self.source { "Preview" } else { "Source" },
                    Action::Source,
                );
            }
        }
        if self.pages.len() > 1 && area.w > 250. {
            button(30., "›", Action::Page(1));
            button(30., "‹", Action::Page(-1));
        }
        let left = 18.;
        let kind = if self.source {
            "Source"
        } else {
            doc.kind.label()
        };
        let label = if self.pages.len() > 1 {
            format!("{} / {}    {kind}", self.page + 1, self.pages.len())
        } else {
            kind.to_owned()
        };
        let title_x = if area.w > 590. {
            if self.pages.len() > 1 { 165. } else { 112. }
        } else {
            left
        };
        if title_x > left {
            ui.text(
                rect(left, y, title_x - left - 5., h),
                &label,
                12.,
                600,
                p::working(),
                false,
            );
        }
        ui.text(
            rect(title_x, y, right - title_x - 4., h),
            &doc.title,
            14.,
            600,
            p::active_title(),
            false,
        );
        let foot = area.y + area.h;
        if size.height > foot + 10. {
            ui.fill(rect(0., foot, area.w, 36.), p::card(), 0.);
            let status = if !doc.summary.is_empty() {
                doc.summary.clone()
            } else {
                match doc.source.lines().count() {
                    1 => "1 line".into(),
                    n => format!("{n} lines"),
                }
            };
            let hint = if self.is_image() {
                "+ / −  Zoom     Drag to pan     0  Fit     Esc  Close"
            } else if doc.rows.iter().any(|r| r.group) {
                "↑ ↓  Move     Enter  Fold     Esc  Close"
            } else {
                "Scroll to read     Esc  Close"
            };
            ui.text(
                rect(left, foot, area.w - 32., 36.),
                self.notice.as_deref().unwrap_or(&status),
                12.,
                500,
                p::active_folder(),
                false,
            );
            if area.w > 690. {
                ui.text(
                    rect(area.w - 295., foot, 288., 36.),
                    hint,
                    12.,
                    400,
                    p::title(),
                    false,
                );
            }
        }
        let mut ui = Paint {
            cache,
            frame: body,
            s,
        };
        if !doc.images.is_empty() {
            let count = doc.images.len();
            let slot = area.w / count as f32;
            let labels = if count == 2 { 28. } else { 0. };
            let h = (area.h - 32. - labels).max(1.);
            let w = (slot - 28.).max(1.);
            self.pan[0] = self.pan[0].clamp(-w * (self.zoom - 1.) / 2., w * (self.zoom - 1.) / 2.);
            self.pan[1] = self.pan[1].clamp(-h * (self.zoom - 1.) / 2., h * (self.zoom - 1.) / 2.);
            for (idx, im) in doc.images.iter().enumerate() {
                let x = slot * idx as f32 + 14.;
                if count == 2 {
                    ui.text(
                        rect(x, area.y + 5., w, 28.),
                        if idx == 0 { "Before" } else { "After" },
                        13.,
                        600,
                        p::active_folder(),
                        false,
                    );
                }
                let factor = (w / im.width as f32).min(h / im.height as f32) * self.zoom;
                let (iw, ih) = (im.width as f32 * factor, im.height as f32 * factor);
                let dx = self.pan[0].clamp(-((iw - w) / 2.).max(0.), ((iw - w) / 2.).max(0.));
                let dy = self.pan[1].clamp(-((ih - h) / 2.).max(0.), ((ih - h) / 2.).max(0.));
                let (vw, vh) = (w.min(iw), h.min(ih));
                let quad = GlyphInstance {
                    pos: [
                        (x + (w - vw) / 2.) * s,
                        (area.y + labels + 16. + (h - vh) / 2.) * s,
                    ],
                    size: [vw * s, vh * s],
                    uv_pos: [((iw - vw) / 2. - dx) / iw, ((ih - vh) / 2. - dy) / ih],
                    uv_size: [vw / iw, vh / ih],
                    colour: [1.; 4],
                    kind: 1,
                    _pad: [0; 3],
                };
                ui.frame.images.push(ImageRow {
                    bitmap: im.clone(),
                    quad,
                });
            }
            return;
        }
        let start = self.lines.partition_point(|l| l.top + l.h < self.offset);
        let signed = doc.rows.iter().any(|r| r.bar < 0.);
        for l in &self.lines[start..] {
            let y = area.y + l.top - self.offset;
            if y > foot {
                break;
            }
            let row = if self.source {
                None
            } else {
                doc.rows.get(l.index)
            };
            let highlight = self.selected == Some(l.index);
            let item = rect(12., y, area.w - 24., l.h);
            let mut x = 36. + 16. * l.depth as f32;
            let mut colour = p::card_body();
            let mut size = 13.;
            let mut weight = 400;
            let mut mono = true;
            let mut bg = None;
            match l.style {
                Style::Body => {
                    mono = false;
                    size = 14.;
                }
                Style::Heading | Style::Subhead | Style::Command => {
                    mono = l.style == Style::Command;
                    weight = 600;
                    size = if l.style == Style::Heading { 21. } else { 15. };
                    colour = p::active_title();
                }
                Style::Code => bg = Some(rgb(0x17191d)),
                Style::Key => {
                    colour = p::working();
                    weight = 600
                }
                Style::Hunk => {
                    colour = rgb(0x9bbdff);
                    bg = Some(rgb(0x20293a));
                }
                Style::Pass | Style::Add => {
                    colour = rgb(0xa5dfbd);
                    bg = Some(rgb(0x1b3029));
                }
                Style::Fail | Style::Remove => {
                    colour = rgb(0xffadb2);
                    bg = Some(rgb(0x392329));
                }
                Style::Muted => colour = p::title(),
                Style::Bar => {
                    mono = false;
                    weight = 500;
                }
                Style::Node => {
                    if let Some(flow) = row.and_then(|r| r.flow.as_ref()) {
                        flow.draw(&mut ui, rect(x, y, (area.w - x - 54.).max(40.), l.h));
                    }
                    continue;
                }
                Style::Table => bg = Some(p::card()),
            }
            if highlight {
                bg = Some(p::row_selected());
            }
            if let Some(c) = bg {
                ui.fill(item, c, if highlight { 5. } else { 0. });
            }
            if let Some(row) = row {
                let mut action = Action::Select(l.index);
                if row.group {
                    action = Action::Toggle(l.index);
                    let closed = row.folded ^ self.toggled.contains(&l.index);
                    if l.first {
                        ui.text(
                            rect(x - 17., y, 17., l.h),
                            if closed { "›" } else { "⌄" },
                            16.,
                            600,
                            p::working(),
                            false,
                        );
                    }
                }
                if !row.group
                    && matches!(doc.kind, Kind::Tests | Kind::Commands)
                    && super::super::location(&row.text).is_some()
                {
                    action = Action::Location(l.index);
                    colour = p::working();
                }
                self.hits.push((item, action));
                if l.style == Style::Bar && l.first {
                    let w = (area.w - x - 24.).max(0.);
                    let unit = if signed { w / 2. } else { w };
                    let value = unit * row.bar;
                    ui.fill(rect(x, y + 31., w, 5.), p::row_selected(), 2.);
                    ui.fill(
                        rect(x + w - unit + value.min(0.), y + 31., value.abs(), 5.),
                        if value.is_sign_negative() {
                            p::failed()
                        } else {
                            p::working()
                        },
                        2.,
                    );
                }
            }
            if let Some(row) = row.filter(|r| !r.emphasis.is_empty() && l.style == Style::Body) {
                let mut runs = Vec::new();
                let mut pos = l.start;
                let end = pos + l.text.len();
                let from = row.emphasis.partition_point(|span| span.end <= pos);
                for span in row.emphasis[from..].iter().take_while(|s| s.start < end) {
                    let start = span.start.max(pos);
                    if start > pos {
                        runs.push(UiRun {
                            text: row.text[pos..start].into(),
                            colour,
                            weight,
                        });
                    }
                    pos = span.end.min(end);
                    runs.push(UiRun {
                        text: row.text[start..pos].into(),
                        colour: p::active_title(),
                        weight: 650,
                    });
                }
                if pos < end {
                    runs.push(UiRun {
                        text: row.text[pos..end].into(),
                        colour,
                        weight,
                    });
                }
                ui.runs(
                    rect(x, y, (area.w - x - 17.).max(1.), l.h),
                    &runs,
                    size,
                    false,
                );
            } else if matches!(l.style, Style::Table | Style::Hunk) && l.text.ends_with('\t') {
                let cols = l.text.split_terminator('\t').count().max(1);
                let cell = (area.w - x - 20.) / cols as f32;
                for value in l.text.split_terminator('\t') {
                    ui.text(rect(x, y, cell - 5., l.h), value, 13., 500, colour, false);
                    x += cell;
                }
            } else {
                ui.text(
                    rect(
                        x,
                        y,
                        area.w - x - 17.,
                        if l.style == Style::Bar { 28. } else { l.h },
                    ),
                    &l.text,
                    size,
                    weight,
                    colour,
                    mono,
                );
            }
        }
        if self.total > area.h {
            let f = area.h / self.total;
            ui.fill(
                rect(area.w - 7., area.y + self.offset * f, 3., area.h * f),
                p::context_bar(),
                1.5,
            );
        }
    }
}

impl flow::Flow {
    fn lr(&self, width: f32) -> bool {
        self.horizontal && width >= self.widths.len() as f32 * 152.
    }
    pub(super) fn height(&self, width: f32) -> f32 {
        16. + 92.
            * if self.lr(width) {
                *self.widths.iter().max().unwrap() as f32
            } else {
                self.widths.len() as f32
            }
    }
    fn draw(&self, ui: &mut Paint<'_>, r: Rect) {
        let lr = self.lr(r.w);
        let positions: Vec<_> = self
            .nodes
            .iter()
            .map(|n| {
                let (rank, count) = (self.widths.len() as f32, self.widths[n.rank] as f32);
                let (x, y, width) = if lr {
                    (
                        (n.rank as f32 + 0.5) / rank,
                        (n.lane as f32 + 0.5) / count,
                        (r.w / rank - 48.).min(190.),
                    )
                } else {
                    (
                        (n.lane as f32 + 0.5) / count,
                        (n.rank as f32 + 0.5) / rank,
                        (r.w / count - 10.).clamp(10., 224.),
                    )
                };
                rect(r.x + r.w * x - width / 2., r.y + r.h * y - 20., width, 40.)
            })
            .collect();
        let edge = p::context_bar();
        for (i, j, label) in &self.edges {
            let (a, b) = (positions[*i], positions[*j]);
            if lr {
                let (x, y, z) = (a.right(), a.y + 20., b.y + 20.);
                let m = (x + b.x) / 2.;
                ui.fill(rect(x, y, m - x + 1., 1.5), edge, 0.);
                ui.fill(rect(m, y.min(z), 1.5, (y - z).abs() + 1.), edge, 0.);
                ui.fill(rect(m, z, b.x - m, 1.5), edge, 0.);
                ui.text(
                    rect(b.x - 10., z - 11., 10., 20.),
                    "›",
                    17.,
                    600,
                    p::working(),
                    false,
                );
                ui.text(
                    rect(m + 3., z - 19., b.x - m - 5., 16.),
                    label,
                    11.,
                    500,
                    p::active_folder(),
                    false,
                );
            } else {
                let (x, y, z) = (a.x + a.w / 2., a.y + a.h, b.x + b.w / 2.);
                let m = (y + b.y) / 2.;
                ui.fill(rect(x, y, 1.5, m - y + 1.), edge, 0.);
                ui.fill(rect(x.min(z), m, (x - z).abs() + 1., 1.5), edge, 0.);
                ui.fill(rect(z, m, 1.5, b.y - m), edge, 0.);
                ui.text(
                    rect(z - 5., b.y - 16., 16., 18.),
                    "⌄",
                    14.,
                    600,
                    p::working(),
                    false,
                );
                ui.text(
                    rect(z + 8., m + 1., 90., 18.),
                    label,
                    11.,
                    500,
                    p::active_folder(),
                    false,
                );
            }
        }
        for (node, slot) in self.nodes.iter().zip(positions) {
            let accent = if node.decision {
                p::waiting()
            } else {
                p::working()
            };
            ui.fill(
                slot,
                if node.decision {
                    rgb(0x392f24)
                } else {
                    rgb(0x253047)
                },
                8.,
            );
            ui.fill(rect(slot.x + 1., slot.y + 9., 3., 22.), accent, 1.5);
            ui.text(
                rect(slot.x + 12., slot.y, slot.w - 17., slot.h),
                &node.label,
                13.,
                600,
                p::active_title(),
                false,
            );
        }
    }
}
