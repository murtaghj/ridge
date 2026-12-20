//! Turn the terminal's visible content into GPU instance lists.

use alacritty_terminal::term::RenderableContent;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::CursorShape;
use bytemuck::{Pod, Zeroable};

use super::glyphs::{ATLAS_SIZE, CellMetrics, GlyphCache, GlyphKey, GlyphKind};
use crate::theme::{Rgba, Theme, resolve};

/// A filled rectangle in physical pixels: cell backgrounds, selection,
/// underlines, the cursor, and (with a [`RectShape`]) tab-strip shapes.
#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy, Debug, PartialEq)]
pub struct RectInstance {
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub colour: [f32; 4],
    /// A [`RectShape`] as `u32`.
    pub shape: u32,
    /// Corner or flare radius, physical px.
    pub radius: f32,
    pub _pad: [u32; 2],
}

/// How the shader fills a rect. Edges are anti-aliased.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum RectShape {
    Plain = 0,
    /// Top corners rounded (the active tab).
    RoundedTop = 1,
    RoundedAll = 2,
    /// Filled except a quarter circle centred on its top-left corner: the
    /// concave corner left of the active tab. `FlareRight` is the mirror.
    FlareLeft = 3,
    FlareRight = 4,
    /// The largest circle that fits.
    Circle = 5,
    /// A soft wash from the tab's rounded upper edge.
    TabGlow = 6,
}

impl RectInstance {
    pub fn shaped(x: f32, y: f32, w: f32, h: f32, colour: Rgba, shape: RectShape, radius: f32) -> RectInstance {
        RectInstance { pos: [x, y], size: [w, h], colour: colour.0, shape: shape as u32, radius, _pad: [0; 2] }
    }
}

/// A glyph quad. `uv_*` are normalised atlas coordinates; `kind` 0 = mask
/// tinted by `colour`, 1 = colour glyph.
#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy, Debug, PartialEq)]
pub struct GlyphInstance {
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub uv_pos: [f32; 2],
    pub uv_size: [f32; 2],
    pub colour: [f32; 4],
    pub kind: u32,
    pub _pad: [u32; 3],
}

impl GlyphInstance {
    /// Draw cached glyph `g` with its bitmap's top-left at (`x`, `y`).
    pub fn at(g: &super::glyphs::Glyph, x: f32, y: f32, colour: Rgba) -> GlyphInstance {
        let atlas = ATLAS_SIZE as f32;
        GlyphInstance {
            pos: [x, y],
            size: [g.rect.w as f32, g.rect.h as f32],
            uv_pos: [g.rect.x as f32 / atlas, g.rect.y as f32 / atlas],
            uv_size: [g.rect.w as f32 / atlas, g.rect.h as f32 / atlas],
            colour: colour.0,
            kind: match g.kind {
                GlyphKind::Mask => 0,
                GlyphKind::Colour => 1,
            },
            _pad: [0; 3],
        }
    }
}

/// One visible strip of a preview. Its height is at most one grid row.
#[derive(Debug)]
pub struct ImageRow {
    pub(crate) bitmap: std::sync::Arc<crate::images::Bitmap>,
    pub(crate) quad: GlyphInstance,
}

/// Everything to draw for one pane. Overlays are separate, later frames.
#[derive(Default, Debug)]
pub struct Frame {
    pub rects: Vec<RectInstance>,
    pub glyphs: Vec<GlyphInstance>,
    pub images: Vec<ImageRow>,
    /// Drawn only inside this (x, y, w, h, physical px), when set.
    pub clip: Option<[f32; 4]>,
}

/// Build the instance lists for one pane whose top-left cell is at `origin`
/// (physical pixels). An unfocused pane draws a hollow cursor.
pub fn build_frame(
    content: RenderableContent<'_>,
    theme: &Theme,
    cache: &mut GlyphCache,
    origin: [f32; 2],
    focused: bool,
) -> Frame {
    build_frame_with_images(content, theme, cache, origin, focused, None)
}

pub(crate) fn build_frame_with_images(
    content: RenderableContent<'_>,
    theme: &Theme,
    cache: &mut GlyphCache,
    origin: [f32; 2],
    focused: bool,
    previews: Option<(&crate::images::Store, usize)>,
) -> Frame {
    let m = cache.metrics();
    let line = line_thickness(&m);
    let offset = content.display_offset as i32;
    let colors = content.colors;
    let selection = content.selection;
    let cursor = content.cursor;
    let hollow = !focused || cursor.shape == CursorShape::HollowBlock;
    let solid_block = cursor.shape == CursorShape::Block && !hollow;

    let mut backgrounds: Vec<RectInstance> = Vec::new();
    let mut lines: Vec<RectInstance> = Vec::new();
    let mut glyphs: Vec<GlyphInstance> = Vec::new();
    let mut images = Vec::new();
    let mut rows = 0;
    let mut cursor_is_wide = false;

    for indexed in content.display_iter {
        let row = indexed.point.line.0 + offset;
        rows = rows.max(row + 1);
        let cell = indexed.cell;
        let flags = cell.flags;
        let x = origin[0] + indexed.point.column.0 as f32 * m.width;
        let y = origin[1] + row as f32 * m.height;
        let is_cursor = indexed.point == cursor.point;
        if is_cursor {
            cursor_is_wide = flags.contains(Flags::WIDE_CHAR);
        }

        let mut fg = resolve(theme, colors, cell.fg, flags & Flags::DIM);
        let mut bg = resolve(theme, colors, cell.bg, Flags::empty());
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if selection.is_some_and(|s| s.contains(indexed.point)) {
            bg = theme.selection;
        }
        if bg != theme.background {
            push_merged(&mut backgrounds, x, y, m.width, m.height, bg);
        }

        let spacer = flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
        if spacer {
            continue;
        }
        let cell_w = if flags.contains(Flags::WIDE_CHAR) { 2.0 * m.width } else { m.width };

        if flags.intersects(Flags::ALL_UNDERLINES) {
            lines.push(rect(x, y + m.baseline + line, cell_w, line, fg));
        }
        if flags.contains(Flags::STRIKEOUT) {
            lines.push(rect(x, y + (m.baseline * 0.65).round(), cell_w, line, fg));
        }

        if flags.contains(Flags::HIDDEN) || cell.c == '\t' {
            continue;
        }
        let mut ch = cell.c;
        if ch == ' ' {
            let Some((store, columns)) = previews else { continue };
            let Some(link) = cell.hyperlink() else { continue };
            let Some((preview, strip)) = store.lookup(link.uri()) else { continue };
            match preview.pixels.get() {
                Some(Some(bitmap)) => {
                    let available = columns.saturating_sub(indexed.point.column.0) as f32 * m.width;
                    let [width, height] = preview.size.map(|d| d as f32);
                    let scale = (m.height / preview.cell_height as f32).min(available / width);
                    let h = height * scale;
                    let top = strip as f32 * m.height;
                    if top < h {
                        let visible = (h - top).min(m.height);
                        images.push(ImageRow {
                            bitmap: bitmap.clone(),
                            quad: GlyphInstance {
                                pos: [x, y], size: [width * scale, visible],
                                uv_pos: [0.0, top / h], uv_size: [1.0, visible / h],
                                colour: [1.0; 4], kind: 1, _pad: [0; 3],
                            },
                        });
                    }
                    continue;
                }
                _ if strip != 0 => continue,
                Some(None) => ch = '▧',
                None => ch = '…',
            }
        }
        let key = GlyphKey {
            ch,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            zerowidth: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
        };
        let Some(g) = cache.get(&key) else { continue };
        let colour = if is_cursor && solid_block { theme.background } else { fg };
        let atlas = ATLAS_SIZE as f32;
        glyphs.push(GlyphInstance {
            pos: [x + g.left, y + m.baseline - g.top],
            size: [g.rect.w as f32, g.rect.h as f32],
            uv_pos: [g.rect.x as f32 / atlas, g.rect.y as f32 / atlas],
            uv_size: [g.rect.w as f32 / atlas, g.rect.h as f32 / atlas],
            colour: colour.0,
            kind: match g.kind {
                GlyphKind::Mask => 0,
                GlyphKind::Colour => 1,
            },
            _pad: [0; 3],
        });
    }

    let mut rects = backgrounds;
    rects.append(&mut lines);

    let cursor_row = cursor.point.line.0 + offset;
    if cursor.shape != CursorShape::Hidden && (0..rows).contains(&cursor_row) {
        let x = origin[0] + cursor.point.column.0 as f32 * m.width;
        let y = origin[1] + cursor_row as f32 * m.height;
        let w = if cursor_is_wide { 2.0 * m.width } else { m.width };
        let c = theme.cursor;
        let t = line;
        match cursor.shape {
            CursorShape::Beam => rects.push(rect(x, y, t, m.height, c)),
            CursorShape::Underline => rects.push(rect(x, y + m.height - t, w, t, c)),
            _ if hollow => {
                rects.push(rect(x, y, w, t, c));
                rects.push(rect(x, y + m.height - t, w, t, c));
                rects.push(rect(x, y + t, t, m.height - 2.0 * t, c));
                rects.push(rect(x + w - t, y + t, t, m.height - 2.0 * t, c));
            },
            _ => rects.push(rect(x, y, w, m.height, c)),
        }
    }

    Frame { rects, glyphs, images, clip: None }
}

/// Thickness of underlines, strikeouts and thin cursors: about 1 logical px.
fn line_thickness(m: &CellMetrics) -> f32 {
    (m.height / 16.0).round().max(1.0)
}

fn rect(x: f32, y: f32, w: f32, h: f32, colour: Rgba) -> RectInstance {
    RectInstance::shaped(x, y, w, h, colour, RectShape::Plain, 0.0)
}

/// Add a cell background, extending the previous one when it is the same
/// colour and directly to the left on the same row.
fn push_merged(rects: &mut Vec<RectInstance>, x: f32, y: f32, w: f32, h: f32, colour: Rgba) {
    if let Some(last) = rects.last_mut()
        && last.pos[1] == y && last.colour == colour.0 && (last.pos[0] + last.size[0] - x).abs() < 0.01 {
            last.size[0] += w;
            return;
        }
    rects.push(rect(x, y, w, h, colour));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::glyphs::CellMetrics;
    use crate::theme::Rgba;
    use alacritty_terminal::Term;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::index::{Column, Line, Point, Side};
    use alacritty_terminal::selection::{Selection, SelectionType};
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    const ORIGIN: [f32; 2] = [40.0, 32.0];

    #[test]
    fn rect_instance_is_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<RectInstance>() % 16, 0);
    }

    #[test]
    fn build_frame_makes_only_plain_rects() {
        let t = term(b"\x1b[41mred\x1b[0m \x1b[4munder\x1b[0m");
        let (f, _, _) = frame(&t, true);
        assert!(!f.rects.is_empty());
        assert!(f.rects.iter().all(|r| r.shape == RectShape::Plain as u32 && r.radius == 0.0));
    }

    fn term(bytes: &[u8]) -> Term<VoidListener> {
        let mut t = Term::new(Config::default(), &TermSize::new(20, 5), VoidListener);
        let mut p: Processor<StdSyncHandler> = Processor::new();
        p.advance(&mut t, bytes);
        t
    }

    fn frame(t: &Term<VoidListener>, focused: bool) -> (Frame, CellMetrics, Theme) {
        let theme = Theme::dark();
        let mut cache = GlyphCache::new(13.0, 2.0);
        let m = cache.metrics();
        let f = build_frame(t.renderable_content(), &theme, &mut cache, ORIGIN, focused);
        (f, m, theme)
    }

    fn rects_of(f: &Frame, colour: Rgba) -> Vec<RectInstance> {
        f.rects.iter().copied().filter(|r| r.colour == colour.0).collect()
    }

    fn width_of(rects: &[RectInstance]) -> f32 {
        rects.iter().map(|r| r.size[0]).sum()
    }

    #[test]
    fn plain_text_makes_one_glyph_per_char_and_no_backgrounds() {
        let (f, _, theme) = frame(&term(b"hi"), true);
        assert_eq!(f.glyphs.len(), 2);
        assert_eq!(f.rects.len(), 1, "only the cursor: {:?}", f.rects);
        assert_eq!(f.rects[0].colour, theme.cursor.0);
    }

    #[test]
    fn glyphs_use_the_foreground_colour() {
        let (f, _, theme) = frame(&term(b"hi"), true);
        assert!(f.glyphs.iter().all(|g| g.colour == theme.foreground.0 && g.kind == 0));
    }

    #[test]
    fn glyph_sits_in_its_cell() {
        let (f, m, _) = frame(&term(b"ab"), true);
        let b = f.glyphs[1];
        assert!(b.pos[0] >= ORIGIN[0] + m.width - 1.0 && b.pos[0] < ORIGIN[0] + 2.0 * m.width);
        assert!(b.pos[1] >= ORIGIN[1] && b.pos[1] + b.size[1] <= ORIGIN[1] + m.height + 1.0);
        assert!(b.uv_size[0] > 0.0 && b.uv_size[0] <= 1.0);
    }

    #[test]
    fn sgr_background_makes_a_rect() {
        let (f, m, theme) = frame(&term(b"\x1b[41m  \x1b[0m"), true);
        let red = rects_of(&f, theme.ansi[1]);
        assert_eq!(width_of(&red), 2.0 * m.width);
        assert_eq!(red[0].pos, ORIGIN);
        assert_eq!(red[0].size[1], m.height);
    }

    #[test]
    fn adjacent_same_colour_backgrounds_merge() {
        let (f, _, theme) = frame(&term(b"\x1b[41mabcd\x1b[0m"), true);
        assert_eq!(rects_of(&f, theme.ansi[1]).len(), 1);
    }

    #[test]
    fn inverse_swaps_colours() {
        let (f, _, theme) = frame(&term(b"\x1b[7mx\x1b[0m"), true);
        // (The cursor, one cell to the right, shares the foreground colour.)
        let at_x: Vec<_> = rects_of(&f, theme.foreground).into_iter().filter(|r| r.pos == ORIGIN).collect();
        assert_eq!(at_x.len(), 1);
        assert_eq!(f.glyphs[0].colour, theme.background.0);
    }

    #[test]
    fn wide_chars_emit_one_glyph_spanning_two_cells() {
        let (f, m, theme) = frame(&term("你好".as_bytes()), true);
        assert_eq!(f.glyphs.len(), 2);
        let cursor = rects_of(&f, theme.cursor);
        assert_eq!(cursor[0].pos[0], ORIGIN[0] + 4.0 * m.width);
    }

    #[test]
    fn wide_char_background_covers_two_cells() {
        let (f, m, theme) = frame(&term("\x1b[41m你\x1b[0m".as_bytes()), true);
        assert_eq!(width_of(&rects_of(&f, theme.ansi[1])), 2.0 * m.width);
    }

    #[test]
    fn spaces_emit_no_glyphs() {
        let (f, _, _) = frame(&term(b"a b"), true);
        assert_eq!(f.glyphs.len(), 2);
    }

    #[test]
    fn hidden_text_emits_no_glyphs() {
        let (f, _, _) = frame(&term(b"\x1b[8msecret\x1b[0m"), true);
        assert!(f.glyphs.is_empty());
    }

    #[test]
    fn block_cursor_draws_its_glyph_in_background_colour() {
        let (f, _, theme) = frame(&term(b"ab\x1b[D"), true); // cursor back onto 'b'
        assert_eq!(f.glyphs[1].colour, theme.background.0);
        assert_eq!(f.glyphs[0].colour, theme.foreground.0);
    }

    #[test]
    fn unfocused_cursor_is_hollow() {
        let (f, _, theme) = frame(&term(b"hi"), false);
        assert_eq!(rects_of(&f, theme.cursor).len(), 4);
        assert!(f.glyphs.iter().all(|g| g.colour == theme.foreground.0));
    }

    #[test]
    fn beam_cursor_is_thin() {
        let (f, m, theme) = frame(&term(b"\x1b[6 q"), true);
        let c = rects_of(&f, theme.cursor);
        assert_eq!(c.len(), 1);
        assert!(c[0].size[0] < m.width / 3.0 && c[0].size[1] == m.height);
    }

    #[test]
    fn hidden_cursor_draws_nothing() {
        let (f, _, _) = frame(&term(b"\x1b[?25l"), true);
        assert!(f.rects.is_empty());
    }

    #[test]
    fn selection_is_highlighted() {
        let mut t = term(b"hi");
        let mut sel = Selection::new(SelectionType::Simple, Point::new(Line(0), Column(0)), Side::Left);
        sel.update(Point::new(Line(0), Column(1)), Side::Right);
        t.selection = Some(sel);
        let (f, m, theme) = frame(&t, true);
        assert_eq!(width_of(&rects_of(&f, theme.selection)), 2.0 * m.width);
    }

    #[test]
    fn underline_and_strikeout_make_line_rects() {
        let (f, m, theme) = frame(&term(b"\x1b[4mu\x1b[0m\x1b[9ms\x1b[0m"), true);
        let lines: Vec<_> = rects_of(&f, theme.foreground)
            .into_iter()
            .filter(|r| r.size[1] < m.height / 4.0)
            .collect();
        assert_eq!(lines.len(), 2, "{:?}", f.rects);
    }

    #[test]
    fn scrolled_off_cursor_is_not_drawn() {
        let mut t = term(&b"x\r\n".repeat(10));
        t.scroll_display(alacritty_terminal::grid::Scroll::Delta(5));
        let (f, _, theme) = frame(&t, true);
        assert!(rects_of(&f, theme.cursor).is_empty());
    }
}
